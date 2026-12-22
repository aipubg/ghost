//! Ghost's file toolset, the FileMemory folder index and the python_runner node.

use anyhow::{bail, Context, Result};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use regex::RegexBuilder;
use rusqlite::params;
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use super::db::Db;
use super::text::truncate_chars;

const MAX_FILE: u64 = 8 * 1024 * 1024;
const TEXT_EXTS: &[&str] = &[
    "txt", "md", "markdown", "rst", "csv", "tsv", "json", "yaml", "yml", "toml", "ini", "cfg",
    "xml", "html", "htm", "css", "js", "ts", "tsx", "jsx", "py", "rs", "go", "java", "kt", "c",
    "h", "cpp", "hpp", "cs", "rb", "php", "sh", "ps1", "bat", "sql", "log", "tex", "vue", "svelte",
    "lua", "swift", "m", "r", "dart", "scala", "pdf", "docx", "xlsx", "pptx", "odt", "ods", "odp",
    "epub", "rtf",
];

pub fn absolute(path: &str) -> Result<PathBuf> {
    let p = super::workmethod::plain_path(path);
    if !p.is_absolute() {
        bail!("use an absolute path (got {path:?})");
    }
    Ok(p)
}

/// The arguments of a file tool with every path written out in full, so that the checks on
/// where it may read and write see the same path the tool uses.
pub fn tidy_paths(
    name: &str,
    input: &serde_json::Value,
    base: Option<&Path>,
) -> Option<serde_json::Value> {
    let keys: &[&str] = match name {
        "read_file" | "read_lines" | "list_dir" | "search_files" | "index_folder"
        | "write_file" | "edit_lines" | "replace_text" | "make_folder" | "recycle_path"
        | "undo_file_change" | "list_file_changes" | "pdf_form_fields" => &["path"],
        "fill_pdf_form" => &["path", "output"],
        "copy_path" | "move_path" => &["from", "to"],
        "run_shell" => {
            let mended = super::workmethod::with_backslashes(input["command"].as_str()?)?;
            let mut out = input.clone();
            out["command"] = mended.into();
            return Some(out);
        }
        _ => return None,
    };
    let mut out = input.clone();
    let mut changed = false;
    for k in keys {
        let Some(said) = input[*k].as_str().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let mut p = super::workmethod::plain_path(said);
        if !p.is_absolute() {
            let Some(b) = base else { continue };
            p = b.join(p);
        }
        let full = p.to_string_lossy().into_owned();
        if full != said {
            out[*k] = full.into();
            changed = true;
        }
    }
    changed.then_some(out)
}

fn squeezed(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// For a path that is not there: what is there that may have been meant.
pub fn not_there(path: &Path) -> String {
    let mut out = format!("{} does not exist.", path.display());
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return out;
    };
    let mut dir = path.parent();
    while dir.is_some_and(|d| !d.is_dir()) {
        dir = dir.and_then(Path::parent);
    }
    if let Some(d) = dir {
        let want = if path.parent() == Some(d) {
            name.clone()
        } else {
            path.strip_prefix(d)
                .ok()
                .and_then(|r| r.components().next())
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let want = squeezed(&want);
        let stem = squeezed(
            Path::new(&want)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&want),
        );
        let mut near: Vec<(usize, String)> = std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .take(5_000)
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let s = squeezed(&n);
                let same = want
                    .chars()
                    .zip(s.chars())
                    .take_while(|(a, b)| a == b)
                    .count();
                let score = if s == want {
                    100
                } else if !stem.is_empty()
                    && (s.contains(&stem) || stem.contains(&s) && s.len() > 2)
                {
                    50 + same
                } else if same >= 3 {
                    same
                } else {
                    return None;
                };
                Some((score, n))
            })
            .collect();
        near.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        if path.parent() != Some(d) {
            out.push_str(&format!(
                " The nearest folder that exists is {}.",
                d.display()
            ));
        }
        if !near.is_empty() {
            out.push_str(&format!(
                " In {} there is: {}.",
                d.display(),
                near.iter()
                    .take(6)
                    .map(|(_, n)| n.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    // The same name in the places people keep files.
    let mut found = Vec::new();
    let started = std::time::Instant::now();
    for root in [
        dirs::desktop_dir(),
        dirs::document_dir(),
        dirs::download_dir(),
    ]
    .into_iter()
    .flatten()
    {
        let walk = walkdir::WalkDir::new(root)
            .max_depth(4)
            .into_iter()
            .filter_entry(|e| e.depth() == 0 || !skip_dir(&e.file_name().to_string_lossy()));
        for e in walk.flatten() {
            if started.elapsed() > Duration::from_millis(900) || found.len() >= 4 {
                break;
            }
            if e.file_name().to_string_lossy().eq_ignore_ascii_case(&name) && e.path() != path {
                found.push(e.path().display().to_string());
            }
        }
    }
    if !found.is_empty() {
        out.push_str(&format!(" The same name is at: {}.", found.join("; ")));
    }
    out.push_str(" Use a path that exists; search_files with `name` finds a file by its name.");
    out
}

/// Text of any file Ghost can read, with the name of its encoding.
fn text_of(path: &Path) -> Result<(String, &'static str)> {
    if super::documents::is_document(path) {
        if let Some(t) = super::documents::read_quick(path)? {
            return Ok((t, "document"));
        }
    }
    read_text(path)
}

/// When a file was last changed, as people write it.
pub fn changed_at(meta: &std::fs::Metadata) -> String {
    meta.modified()
        .map(|t| {
            chrono::DateTime::<chrono::Local>::from(t)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn size_of(bytes: u64) -> String {
    match bytes {
        0..=9_999 => format!("{bytes} bytes"),
        10_000..=999_999 => format!("{} KB", bytes / 1_000),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

/// How many threads look through folders and files. More of them only wait for the disk.
fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 8)
}

/// Shows everything below a folder to `look`, on several threads, what is near the top first,
/// until `stop` is set. For a folder, `look` says whether to go into it. Links are not followed.
fn walk_wide(
    root: &Path,
    stop: &AtomicBool,
    look: &(dyn Fn(&std::fs::DirEntry, std::fs::FileType) -> bool + Sync),
) {
    // The folders not read yet, and how many are being read.
    let waiting = Mutex::new((VecDeque::from([root.to_owned()]), 0usize));
    let more = Condvar::new();
    let work = || loop {
        let folder = {
            let mut w = waiting.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(next) = w.0.pop_front() {
                    w.1 += 1;
                    break next;
                }
                if w.1 == 0 {
                    return;
                }
                w = more.wait(w).unwrap_or_else(|p| p.into_inner());
            }
        };
        let mut below = Vec::new();
        for e in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let Ok(kind) = e.file_type() else { continue };
            if look(&e, kind) && kind.is_dir() {
                below.push(e.path());
            }
        }
        let mut w = waiting.lock().unwrap_or_else(|p| p.into_inner());
        w.0.extend(below);
        w.1 -= 1;
        drop(w);
        more.notify_all();
    };
    std::thread::scope(|s| {
        for _ in 0..threads() {
            s.spawn(work);
        }
    });
}

/// Files and folders by name, newest first, or with `largest` only files, the largest first.
pub fn find_names(root: Option<&Path>, name: &str, limit: usize, largest: bool) -> Result<String> {
    let home = dirs::home_dir();
    let root = match root {
        Some(r) => r.to_owned(),
        None => home.clone().context("no home folder")?,
    };
    if !root.exists() {
        bail!("{}", not_there(&root));
    }
    let glob = if name.contains(['*', '?', '[']) {
        Some(
            globset::GlobBuilder::new(name.rsplit(['/', '\\']).next().unwrap_or(name))
                .case_insensitive(true)
                .build()
                .with_context(|| format!("bad name pattern {name:?}"))?
                .compile_matcher(),
        )
    } else {
        None
    };
    let words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    if glob.is_none() && words.is_empty() {
        bail!("give part of the name, or a pattern like *.pdf");
    }
    let started = std::time::Instant::now();
    let stopped = AtomicBool::new(false);
    let found: Mutex<Vec<(PathBuf, std::fs::Metadata)>> = Mutex::default();
    let at_home = home.as_deref() == Some(root.as_path());
    walk_wide(&root, &stopped, &|e, kind| {
        if started.elapsed() > Duration::from_secs(12) {
            stopped.store(true, Ordering::Relaxed);
            return false;
        }
        let n = e.file_name();
        let n = n.to_string_lossy();
        let low = n.to_lowercase();
        if kind.is_dir()
            && (matches!(
                low.as_str(),
                "node_modules"
                    | ".git"
                    | "__pycache__"
                    | "$recycle.bin"
                    | "system volume information"
                    | "winsxs"
                    | "installer"
            ) || at_home && low == "appdata")
        {
            return false;
        }
        let hit = match &glob {
            Some(g) => g.is_match(&*n),
            None => words.iter().all(|w| low.contains(w)),
        };
        if hit && !(largest && kind.is_dir()) {
            if let Ok(meta) = e.metadata() {
                found
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push((e.path(), meta));
            }
        }
        true
    });
    let stopped = stopped.into_inner();
    let mut found = found.into_inner().unwrap_or_else(|p| p.into_inner());
    let changed = |m: &std::fs::Metadata| m.modified().unwrap_or(std::time::UNIX_EPOCH);
    if largest {
        found.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    } else {
        found.sort_by(|a, b| {
            changed(&b.1)
                .cmp(&changed(&a.1))
                .then_with(|| a.0.cmp(&b.0))
        });
    }
    let total = found.len();
    let mut out = if total == 0 {
        format!("Nothing named like {name:?} under {}.", root.display())
    } else {
        let shown: Vec<String> = found
            .iter()
            .take(limit)
            .map(|(path, meta)| {
                let kind = if meta.is_dir() {
                    "folder".to_owned()
                } else {
                    size_of(meta.len())
                };
                format!("{} ({kind}, {})", path.display(), changed_at(meta))
            })
            .collect();
        format!(
            "{total} found under {}, {} first:\n{}",
            root.display(),
            if largest { "largest" } else { "newest" },
            shown.join("\n")
        )
    };
    if total > limit {
        out.push_str(&format!("\n… {} more", total - limit));
    }
    if stopped {
        out.push_str(
            "\n(Stopped after 12 seconds: not everything was looked at. Pass a narrower `path`.)",
        );
    }
    Ok(out)
}

/// Numbered lines around a change, so that the one who made it can see what came of it.
fn around(text: &str, from: usize, to: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let (a, b) = (from.saturating_sub(3), (to + 2).min(lines.len()));
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate().take(b).skip(a) {
        if b - a > 24 && i > a + 11 && i + 12 < b {
            if i == a + 12 {
                out.push_str("   …\n");
            }
            continue;
        }
        out.push_str(&format!("{:>6}: {}\n", i + 1, truncate_chars(l, 200)));
    }
    out
}

/// Text left out of a "whole" file ("// … rest of the code unchanged"): the line it stands on.
pub fn left_out(content: &str) -> Option<(usize, String)> {
    const SAID: [&str; 18] = [
        "rest of the",
        "rest of your",
        "existing code",
        "remaining code",
        "previous code",
        "other code",
        "remains unchanged",
        "remain unchanged",
        "stays the same",
        "same as before",
        "same as above",
        "unchanged code",
        "code unchanged",
        "omitted for brevity",
        "truncated for brevity",
        "shortened for brevity",
        "keep the existing",
        "keep existing",
    ];
    content.lines().enumerate().find_map(|(i, l)| {
        let t = l.trim();
        if t.chars().count() > 120 {
            return None;
        }
        let low = t.to_lowercase();
        let marked = [
            "//", "#", "--", "/*", "<!--", "*", ";", "%", "...", "…", "[", "(", "{/*", "\"\"\"",
        ]
        .iter()
        .any(|m| t.starts_with(m));
        let dots = low.contains("...")
            || low.contains('…')
            || low.contains("brevity")
            || low.contains("unchanged")
            || low.contains("here")
            || low.contains("same");
        (marked && dots && SAID.iter().any(|s| low.contains(s))).then(|| (i + 1, t.to_owned()))
    })
}

/// What is wrong with the form of a file just written, if it can be told at once.
pub async fn form_error(path: &Path, text: &str) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "json" | "ipynb" | "webmanifest" => {
            serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
                .err()
                .map(|e| format!("not valid JSON: {e}"))
        }
        "jsonl" | "ndjson" => text
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty())
            .find_map(|(i, l)| {
                serde_json::from_str::<serde_json::Value>(l)
                    .err()
                    .map(|e| format!("line {} is not valid JSON: {e}", i + 1))
            }),
        "yaml" | "yml" => {
            use serde::Deserialize;
            serde_yaml::Deserializer::from_str(text)
                .find_map(|d| serde_yaml::Value::deserialize(d).err())
                .map(|e| format!("not valid YAML: {e}"))
        }
        "csv" => {
            let wide: Vec<usize> = text
                .lines()
                .filter(|l| !l.trim().is_empty() && !l.contains('"'))
                .map(|l| l.matches(',').count())
                .collect();
            let first = *wide.first()?;
            let odd = wide.iter().filter(|n| **n != first).count();
            (odd > 0 && first > 0 && text.lines().all(|l| !l.contains('"'))).then(|| format!("{odd} row(s) do not have as many columns as the first one; a value with a comma needs quotes"))
        }
        "py" => {
            let python = tokio::task::spawn_blocking(crate::python_bridge::find_python)
                .await
                .ok()??;
            let mut cmd = tokio::process::Command::new(python);
            cmd.args(["-I", "-X", "utf8", "-c", "import ast,sys\ntry:\n ast.parse(open(sys.argv[1],encoding='utf-8-sig').read())\nexcept SyntaxError as e:\n print(f'line {e.lineno}: {e.msg}')"])
                .arg(path)
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true);
            #[cfg(windows)]
            cmd.creation_flags(0x0800_0000);
            let out = tokio::time::timeout(Duration::from_secs(6), cmd.output())
                .await
                .ok()?
                .ok()?;
            let said = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            (!said.is_empty()).then(|| format!("Python cannot read it: {said}"))
        }
        _ => None,
    }
}

fn globs(patterns: &[String]) -> Result<Option<GlobSet>> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        // Windows does not tell "x.PDF" from "x.pdf".
        b.add(
            GlobBuilder::new(p)
                .case_insensitive(true)
                .build()
                .with_context(|| format!("bad glob {p:?}"))?,
        );
    }
    Ok(Some(b.build()?))
}

fn hidden(rel: &Path) -> bool {
    rel.components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
}

fn skip_dir(name: &str) -> bool {
    let lc = name.to_ascii_lowercase();
    matches!(
        lc.as_str(),
        "node_modules"
            | "target"
            | ".git"
            | "__pycache__"
            | ".venv"
            | "venv"
            | "dist"
            | "build"
            | "windows"
            | "winsxs"
            | "$recycle.bin"
            | "system volume information"
            | "installer"
            | "cache"
            | "code cache"
            | "gpucache"
    )
}

/// Windows-1252 for the bytes 0x80..=0x9F. The five unassigned ones map to themselves,
/// so every byte has exactly one character and back.
const CP1252: [char; 32] = [
    '\u{20AC}', '\u{81}', '\u{201A}', '\u{192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2C6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8D}', '\u{17D}', '\u{8F}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2DC}', '\u{2122}', '\u{161}', '\u{203A}', '\u{153}', '\u{9D}', '\u{17E}', '\u{178}',
];

fn from_1252(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| match b {
            0x80..=0x9F => CP1252[(b - 0x80) as usize],
            b => char::from(*b),
        })
        .collect()
}

fn to_1252(text: &str) -> Option<Vec<u8>> {
    text.chars()
        .map(|c| match CP1252.iter().position(|x| *x == c) {
            Some(i) => Some(0x80 + i as u8),
            None => u8::try_from(c as u32)
                .ok()
                .filter(|b| !(0x80..=0x9F).contains(b)),
        })
        .collect()
}

/// Read a file as text, with the name of its encoding. One ending in "damaged" could
/// not be read exactly: good for reading and searching, never for writing back.
pub fn read_text(path: &Path) -> Result<(String, &'static str)> {
    let meta =
        std::fs::metadata(path).with_context(|| format!("cannot open {}", path.display()))?;
    if meta.len() > MAX_FILE {
        bail!(
            "{} is larger than {} MB",
            path.display(),
            MAX_FILE / 1_048_576
        );
    }
    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    (&mut file).take(8_192).read_to_end(&mut bytes)?;
    let utf16 = bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]);
    // The beginning of a picture or a program tells: the rest of it need not be read.
    if !utf16 && bytes.contains(&0) {
        bail!("{} looks like a binary file", path.display());
    }
    file.read_to_end(&mut bytes)?;
    if utf16 {
        let le = bytes[0] == 0xFF;
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| {
                if le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .collect();
        return Ok(match String::from_utf16(&units) {
            Ok(s) if bytes.len() % 2 == 0 => (s, if le { "utf-16le" } else { "utf-16be" }),
            _ => (String::from_utf16_lossy(&units), "utf-16-damaged"),
        });
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Ok(match std::str::from_utf8(rest) {
            Ok(s) => (s.to_owned(), "utf-8-bom"),
            Err(_) => (String::from_utf8_lossy(rest).into_owned(), "utf-8-damaged"),
        });
    }
    match String::from_utf8(bytes) {
        Ok(s) => Ok((s, "utf-8")),
        Err(e) => {
            let bytes = e.into_bytes();
            let lossy = String::from_utf8_lossy(&bytes).into_owned();
            // Some proper UTF-8 in it: a damaged UTF-8 file. None: an older single-byte one.
            if lossy.chars().any(|c| !c.is_ascii() && c != '\u{FFFD}') {
                Ok((lossy, "utf-8-damaged"))
            } else {
                Ok((from_1252(&bytes), "windows-1252"))
            }
        }
    }
}

/// Refuse an edit that could not be written back exactly.
fn check_editable(path: &Path, text: &str, encoding: &str, added: &str) -> Result<()> {
    if encoding.ends_with("damaged") {
        bail!(
            "{} contains bytes that are not valid text in its encoding; editing it would change characters you did not ask to change, so nothing was written",
            path.display()
        );
    }
    if encoding == "windows-1252" {
        // The exact code page is a guess. Characters the file already has keep their bytes; new ones might not.
        if let Some(c) = added.chars().find(|c| !c.is_ascii() && !text.contains(*c)) {
            bail!(
                "{} is not a Unicode file and '{c}' is not in it yet, so it might be written wrongly; nothing was written",
                path.display()
            );
        }
    }
    Ok(())
}

fn write_text(path: &Path, text: &str, encoding: &str) -> Result<()> {
    let bytes: Vec<u8> = match encoding {
        "utf-16le" => [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(|u| u.to_le_bytes()))
            .collect(),
        "utf-16be" => [0xFE, 0xFF]
            .into_iter()
            .chain(text.encode_utf16().flat_map(|u| u.to_be_bytes()))
            .collect(),
        "utf-8-bom" => [0xEF, 0xBB, 0xBF].into_iter().chain(text.bytes()).collect(),
        "windows-1252" => to_1252(text).context(
            "a character cannot be written in this file's encoding; nothing was written",
        )?,
        "utf-8" => text.as_bytes().to_vec(),
        other => bail!(
            "{} ({other}) cannot be written back exactly; nothing was written",
            path.display()
        ),
    };
    let tmp = path.with_extension(format!(
        "{}.ghost-tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("")
    ));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).or_else(|_| {
        let r = std::fs::copy(&tmp, path).map(|_| ());
        let _ = std::fs::remove_file(&tmp);
        r
    })?;
    Ok(())
}

fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

// ── search_in_files ──────────────────────────────────────────────────────────

pub struct SearchOptions {
    pub pattern: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub max_results: usize,
    pub context: usize,
    pub include_hidden: bool,
}

/// The content of the file is not on this PC: reading it would download it (OneDrive).
fn only_online(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    meta.file_attributes() & (OFFLINE | RECALL_ON_DATA_ACCESS) != 0
}

/// The lines of one text that match, with the lines around them: how many there are, and how
/// they are shown. At most `most` of them.
fn matching_lines(
    path: &Path,
    text: &str,
    re: &regex::Regex,
    context: usize,
    most: usize,
) -> (usize, String) {
    let lines: Vec<&str> = text.lines().collect();
    let (mut out, mut hits, mut shown_until) = (String::new(), 0usize, 0usize);
    for (i, line) in lines.iter().enumerate() {
        if hits == most {
            break;
        }
        if !re.is_match(line) {
            continue;
        }
        hits += 1;
        let from = i.saturating_sub(context).max(shown_until);
        let to = (i + context + 1).min(lines.len());
        if shown_until > 0 && from > shown_until {
            out.push_str("  ...\n");
        }
        if shown_until == 0 {
            out.push_str(&format!("{}\n", path.display()));
        }
        for (j, l) in lines.iter().enumerate().take(to).skip(from) {
            let mark = if j == i { ">" } else { " " };
            out.push_str(&format!("{mark}{:>6}: {}\n", j + 1, truncate_chars(l, 300)));
        }
        shown_until = to;
    }
    (hits, out)
}

pub fn search(root: &Path, o: &SearchOptions) -> Result<String> {
    if o.pattern.is_empty() {
        bail!("pattern is required");
    }
    if !root.exists() {
        bail!("{}", not_there(root));
    }
    let as_regex = if o.regex {
        RegexBuilder::new(&o.pattern)
            .case_insensitive(!o.case_sensitive)
            .multi_line(true)
            .build()
            .ok()
    } else {
        None
    };
    // "foo(" is not a regex, but it is something to look for.
    let re = if let Some(re) = as_regex {
        re
    } else {
        RegexBuilder::new(&regex::escape(&o.pattern))
            .case_insensitive(!o.case_sensitive)
            .build()?
    };
    let include = globs(&o.include)?;
    let exclude = globs(&o.exclude)?;
    const MOST_ENTRIES: usize = 60_000;
    const TIME: Duration = Duration::from_secs(12);
    let started = std::time::Instant::now();
    let stopped: Mutex<Option<&'static str>> = Mutex::new(None);
    let stop = AtomicBool::new(false);
    let halt = |why: &'static str| {
        stopped
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_or_insert(why);
        stop.store(true, Ordering::Relaxed);
    };

    // What there is to read.
    let (scanned, away) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let found: Mutex<Vec<PathBuf>> = Mutex::default();
    if root.is_file() {
        found
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(root.to_owned());
    } else {
        walk_wide(root, &stop, &|e, kind| {
            if scanned.fetch_add(1, Ordering::Relaxed) >= MOST_ENTRIES {
                halt("the limit of 60,000 entries");
                return false;
            }
            if started.elapsed() >= TIME {
                halt("the limit of 12 seconds");
                return false;
            }
            if kind.is_dir() {
                return !skip_dir(&e.file_name().to_string_lossy());
            }
            if !kind.is_file() {
                return false;
            }
            let path = e.path();
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let wanted = (o.include_hidden || !hidden(rel))
                && include.as_ref().is_none_or(|g| g.is_match(rel))
                && !exclude.as_ref().is_some_and(|g| g.is_match(rel));
            if wanted {
                if e.metadata().is_ok_and(|m| only_online(&m)) {
                    away.fetch_add(1, Ordering::Relaxed);
                } else {
                    found.lock().unwrap_or_else(|p| p.into_inner()).push(path);
                }
            }
            false
        });
    }
    let mut paths = found.into_inner().unwrap_or_else(|p| p.into_inner());
    // What is near the top first: one deep folder of thousands of files must not use up the time
    // for all the others.
    paths.sort_by_cached_key(|p| (p.components().count(), p.clone()));

    // Reading it, in order, until there are enough matches.
    stop.store(false, Ordering::Relaxed);
    let (next, read, unread, seen) = (
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    );
    let matched: Mutex<Vec<(usize, String)>> = Mutex::default();
    let look = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let Some(path) = paths.get(i) else { return };
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if started.elapsed() >= TIME {
            halt("the limit of 12 seconds");
            return;
        }
        let Ok((text, _)) = text_of(path) else {
            unread.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        read.fetch_add(1, Ordering::Relaxed);
        let (n, _) = matching_lines(path, &text, &re, 0, o.max_results);
        if n > 0 {
            matched
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((i, text));
            if seen.fetch_add(n, Ordering::Relaxed) + n >= o.max_results {
                stop.store(true, Ordering::Relaxed);
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 0..threads().min(paths.len()) {
            s.spawn(look);
        }
    });
    let mut matched = matched.into_inner().unwrap_or_else(|p| p.into_inner());
    matched.sort_by_key(|(i, _)| *i);
    let (mut out, mut hits) = (String::new(), 0usize);
    for (i, text) in &matched {
        let (n, lines) = matching_lines(&paths[*i], text, &re, o.context, o.max_results - hits);
        hits += n;
        out.push_str(&lines);
        if hits == o.max_results {
            out.push_str(&format!("(stopped after {hits} matches)\n"));
            break;
        }
    }
    let (files, unread, away) = (read.into_inner(), unread.into_inner(), away.into_inner());
    let stopped_reason = stopped.into_inner().unwrap_or_else(|p| p.into_inner());
    let mut suffix = stopped_reason
        .map(|r| format!("\n(stopped early at {r}, so this is NOT the whole folder; pass a narrower path or glob pattern)"))
        .unwrap_or_default();
    if hits == 0 && unread > 0 {
        suffix.push_str(&format!(
            "\n({unread} file(s) are not text and were not searched.)"
        ));
    }
    if away > 0 {
        suffix.push_str(&format!(
            "\n({away} file(s) are only online, in OneDrive, and were not searched.)"
        ));
    }
    if hits == 0 {
        return Ok(format!("No matches in {files} searched files.{suffix}"));
    }
    Ok(format!(
        "{hits} matches in {files} searched files.\n{out}{suffix}"
    ))
}

// ── read_file_segment ────────────────────────────────────────────────────────

pub fn read_lines(path: &Path, start: usize, end: Option<usize>) -> Result<String> {
    if !path.exists() {
        bail!("{}", not_there(path));
    }
    let (text, encoding) = text_of(path)?;
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Ok(format!("{} is empty (0 lines).", path.display()));
    }
    let start = start.max(1);
    let end = end.unwrap_or(start + 199).min(lines.len()).min(start + 399);
    if start > lines.len() {
        bail!("{} has only {} lines", path.display(), lines.len());
    }
    let mut out = format!(
        "{} (lines {start}-{end} of {}, {encoding})\n",
        path.display(),
        lines.len()
    );
    for (i, l) in lines.iter().enumerate().take(end).skip(start - 1) {
        out.push_str(&format!("{:>6}: {}\n", i + 1, truncate_chars(l, 2_000)));
    }
    if end < lines.len() {
        out.push_str(&format!(
            "… {} more lines; go on with start={}\n",
            lines.len() - end,
            end + 1
        ));
    }
    Ok(out)
}

// ── apply_text_edits ─────────────────────────────────────────────────────────

/// Replace lines start..=end (1-based) with `replacement`, keeping encoding,
/// newline style and the trailing newline. end = start - 1 inserts before start.
pub fn edit_lines(
    path: &Path,
    start: usize,
    end: Option<usize>,
    replacement: &str,
) -> Result<String> {
    if !path.exists() {
        bail!("{}", not_there(path));
    }
    let (text, encoding) = read_text(path)?;
    check_editable(path, &text, encoding, replacement)?;
    let nl = newline_of(&text);
    let trailing = text.ends_with('\n');
    // Lines with their own endings: the ones not edited stay byte for byte.
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
    let end = end.unwrap_or(start);
    if start == 0 || start > lines.len() + 1 || end + 1 < start || end > lines.len() {
        bail!(
            "line range {start}-{end} is outside 1-{} (end = start-1 inserts)",
            lines.len()
        );
    }
    let new: Vec<String> = if replacement.is_empty() {
        vec![]
    } else {
        replacement
            .replace("\r\n", "\n")
            .split('\n')
            .map(|l| format!("{l}{nl}"))
            .collect()
    };
    let removed = end + 1 - start;
    let added = new.len();
    if !new.is_empty() && start > lines.len() {
        if let Some(last) = lines.last_mut().filter(|l| !l.ends_with('\n')) {
            last.push_str(nl);
        }
    }
    lines.splice(start - 1..end, new);
    if !trailing {
        if let Some(last) = lines.last_mut() {
            let bare = last.trim_end_matches(['\r', '\n']).len();
            last.truncate(bare);
        }
    }
    let after = lines.concat();
    write_text(path, &after, encoding)?;
    Ok(format!(
        "Replaced {removed} line(s) with {added} in {} ({encoding}, {}). Now:\n{}",
        path.display(),
        if nl == "\r\n" { "CRLF" } else { "LF" },
        around(&after, start, start + added.max(1) - 1)
    ))
}

/// Lines compared without what models get wrong: blanks at the end, curly quotes, hard spaces.
fn loose(line: &str) -> String {
    line.trim_end()
        .chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2013}' | '\u{2014}' => '-',
            '\u{a0}' => ' ',
            c => c,
        })
        .collect()
}

/// Where the lines of `find` stand in the text, apart from such slips: (first line, how many,
/// the indentation the text has and `find` has not).
fn loose_places(lines: &[&str], find: &str) -> Vec<(usize, usize, String, String)> {
    let want: Vec<String> = find.trim_matches('\n').lines().map(loose).collect();
    if want.is_empty() || want.iter().all(|w| w.trim().is_empty()) || want.len() > lines.len() {
        return vec![];
    }
    let indent = |s: &str| s[..s.len() - s.trim_start().len()].to_owned();
    let mut out = Vec::new();
    for at in 0..=lines.len() - want.len() {
        let have: Vec<String> = lines[at..at + want.len()]
            .iter()
            .map(|l| loose(l))
            .collect();
        if have == want {
            out.push((at, want.len(), String::new(), String::new()));
            continue;
        }
        // The same block, all of it further in or further out.
        if have
            .iter()
            .zip(&want)
            .all(|(h, w)| h.trim_start() == w.trim_start())
        {
            let Some(k) = want.iter().position(|w| !w.trim().is_empty()) else {
                continue;
            };
            let (h, w) = (indent(&have[k]), indent(&want[k]));
            let same = have.iter().zip(&want).all(|(a, b)| {
                b.trim().is_empty() || {
                    let (ia, ib) = (indent(a), indent(b));
                    ib.strip_prefix(w.as_str())
                        .is_some_and(|rest| format!("{h}{rest}") == ia)
                }
            });
            if same {
                out.push((at, want.len(), h, w));
            }
        }
    }
    out
}

/// The line most like the first line looked for.
fn nearest_line(lines: &[&str], find: &str) -> Option<usize> {
    let first = find
        .lines()
        .map(str::trim)
        .find(|l| l.chars().count() > 2)?;
    let words: Vec<String> = first
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        return None;
    }
    let (score, at) = lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let low = l.to_lowercase();
            (
                words.iter().filter(|w| low.contains(w.as_str())).count() * 100 / words.len(),
                i,
            )
        })
        .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)))?;
    (score >= 50).then_some(at)
}

/// Replace exact text; it must occur exactly `expected` times (default 1).
pub fn replace_text(path: &Path, find: &str, replace: &str, expected: usize) -> Result<String> {
    if find.is_empty() {
        bail!("`find` must not be empty");
    }
    if !path.exists() {
        bail!("{}", not_there(path));
    }
    if find == replace {
        bail!("`find` and `replace` are the same text; nothing would change");
    }
    let (text, encoding) = read_text(path)?;
    let nl = newline_of(&text);
    let find_n = find.replace("\r\n", "\n").replace('\n', nl);
    let repl_n = replace.replace("\r\n", "\n").replace('\n', nl);
    let count = text.matches(&find_n).count();
    if count == expected {
        check_editable(path, &text, encoding, replace)?;
        let after = text.replace(&find_n, &repl_n);
        let from = text[..text.find(&find_n).unwrap_or(0)]
            .lines()
            .count()
            .max(1);
        write_text(path, &after, encoding)?;
        return Ok(format!(
            "Replaced {count} occurrence(s) in {}. Now:\n{}",
            path.display(),
            around(&after, from, from + repl_n.lines().count().max(1) - 1)
        ));
    }
    let raw: Vec<&str> = text.split_inclusive('\n').collect();
    let lines: Vec<&str> = raw
        .iter()
        .map(|l| l.trim_end_matches(['\r', '\n']))
        .collect();
    if count == 0 && expected == 1 {
        if let [(at, many, more, less)] = loose_places(&lines, find).as_slice() {
            check_editable(path, &text, encoding, replace)?;
            let body: Vec<String> = replace
                .replace("\r\n", "\n")
                .trim_matches('\n')
                .split('\n')
                .map(|l| {
                    if l.trim().is_empty() {
                        String::new()
                    } else {
                        l.strip_prefix(less.as_str())
                            .map_or_else(|| l.to_owned(), |rest| format!("{more}{rest}"))
                    }
                })
                .collect();
            // Every line keeps the ending the old one had.
            let ending = |k: usize| {
                raw.get(k)
                    .map_or("", |l| &l[l.trim_end_matches(['\r', '\n']).len()..])
            };
            let last = ending(at + many - 1);
            let mut after: String = raw[..*at].concat();
            if !replace.trim().is_empty() {
                for (k, l) in body.iter().enumerate() {
                    after.push_str(l);
                    after.push_str(if k + 1 == body.len() { last } else { nl });
                }
            }
            after.push_str(&raw[at + many..].concat());
            write_text(path, &after, encoding)?;
            return Ok(format!(
                "Replaced the block at line {} in {} (it was there with other spaces or quotes than you gave). Now:\n{}",
                at + 1,
                path.display(),
                around(&after, at + 1, at + body.len())
            ));
        }
    }
    let mut why = format!(
        "found the text {count} time(s) in {}, expected {expected}; nothing was changed.",
        path.display()
    );
    if count == 0 {
        if let Some(at) = nearest_line(&lines, find) {
            why.push_str(&format!(" The closest place is:\n{}Copy the text exactly from there (without the line numbers), or use edit_lines.", around(&text, at + 1, at + find.lines().count())));
        } else {
            why.push_str(" Nothing in the file is like it: read the file first.");
        }
    } else {
        let at: Vec<String> = text
            .match_indices(&find_n)
            .take(8)
            .map(|(i, _)| (text[..i].matches('\n').count() + 1).to_string())
            .collect();
        why.push_str(&format!(" It is at line(s) {}. Give a longer snippet that is there once, or pass count={count} to change all of them.", at.join(", ")));
    }
    bail!("{why}")
}

// ── Paths ────────────────────────────────────────────────────────────────────

pub fn make_folder(path: &Path) -> Result<String> {
    std::fs::create_dir_all(path)?;
    Ok(format!("Folder ready: {}", path.display()))
}

/// "Into this folder" means under the same name in it.
fn into_folder(from: &Path, to: &Path) -> PathBuf {
    match from.file_name() {
        Some(n) if to.is_dir() && !to.join(n).exists() => to.join(n),
        _ => to.to_owned(),
    }
}

pub fn copy_path(from: &Path, to: &Path) -> Result<String> {
    if !from.exists() {
        bail!("{}", not_there(from));
    }
    let to = &into_folder(from, to);
    if from.is_dir() && to.starts_with(from) {
        bail!("a folder cannot be copied into itself");
    }
    if to.exists() {
        bail!(
            "{} already exists; choose another destination",
            to.display()
        );
    }
    if from.is_dir() {
        let mut n = 0;
        let mut missed: Vec<String> = Vec::new();
        for e in walkdir::WalkDir::new(from) {
            let e = match e {
                Ok(e) => e,
                Err(e) => {
                    missed.push(e.to_string());
                    continue;
                }
            };
            let dest = to.join(e.path().strip_prefix(from)?);
            if e.file_type().is_dir() {
                std::fs::create_dir_all(&dest)?;
            } else if let Err(why) = std::fs::copy(e.path(), &dest) {
                missed.push(format!("{}: {why}", e.path().display()));
            } else {
                n += 1;
            }
        }
        if !missed.is_empty() {
            bail!(
                "copied {n} files to {}, but {} could not be copied: {}",
                to.display(),
                missed.len(),
                missed
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; ")
            );
        }
        Ok(format!("Copied folder ({n} files) to {}", to.display()))
    } else {
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::copy(from, to)?;
        Ok(format!("Copied to {}", to.display()))
    }
}

pub fn move_path(from: &Path, to: &Path) -> Result<String> {
    if !from.exists() {
        bail!("{}", not_there(from));
    }
    // Only the capitals change: Windows calls that the same file.
    let renamed =
        from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase() && from != to;
    let to = &if renamed {
        to.to_owned()
    } else {
        into_folder(from, to)
    };
    if from.is_dir() && to.starts_with(from) && !renamed {
        bail!("a folder cannot be moved into itself");
    }
    if to.exists() && !renamed {
        bail!(
            "{} already exists; choose another destination",
            to.display()
        );
    }
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    if let Err(e) = std::fs::rename(from, to) {
        // 17: to another drive, where moving is copying and then deleting.
        if e.raw_os_error() != Some(17) {
            return Err(e).with_context(|| format!("moving {}", from.display()));
        }
        copy_path(from, to)?;
        win::recycle(from).with_context(|| {
            format!(
                "copied to {}, but the original could not be moved to the Recycle Bin",
                to.display()
            )
        })?;
        return Ok(format!(
            "Moved to {} (another drive; the original is in the Recycle Bin)",
            to.display()
        ));
    }
    Ok(format!("Moved to {}", to.display()))
}

/// Delete to the Recycle Bin, never permanently.
pub fn recycle(path: &Path) -> Result<String> {
    if !path.exists() {
        bail!("{}", not_there(path));
    }
    if path.parent().is_none() || path.components().count() <= 2 {
        bail!("refusing to recycle a drive root or top-level system path");
    }
    win::recycle(path)?;
    Ok(format!("Moved {} to the Recycle Bin.", path.display()))
}

// ── FileMemory: an indexed folder the agent can search ───────────────────────

pub fn index_folder(db: &Db, folder: &Path, extensions: &[String]) -> Result<String> {
    if !db.fts {
        bail!("folder search needs SQLite FTS5");
    }
    if !folder.is_dir() {
        bail!("{} is not a folder", folder.display());
    }
    let key = folder.to_string_lossy().to_string();
    let exts: Vec<String> = if extensions.is_empty() {
        TEXT_EXTS.iter().map(|s| s.to_string()).collect()
    } else {
        extensions
            .iter()
            .map(|e| e.trim_start_matches('.').to_lowercase())
            .collect()
    };
    let (mut added, mut unchanged, mut chunks_total) = (0usize, 0usize, 0usize);
    let mut seen = Vec::new();
    let walker = walkdir::WalkDir::new(folder)
        .max_depth(12)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || !(e.file_type().is_dir()
                    && (skip_dir(&e.file_name().to_string_lossy())
                        || e.file_name().to_string_lossy().starts_with('.')))
        });
    for entry in walker
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
    {
        let ext = entry
            .path()
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !exts.contains(&ext) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.len()
            > if super::documents::is_document(entry.path()) {
                30
            } else {
                2
            } * 1024
                * 1024
        {
            continue;
        }
        let path = entry.path().to_string_lossy().to_string();
        let mtime = stamp(&meta);
        seen.push(path.clone());
        let known: Option<(i64, String)> = db.with(|c| {
            Ok(c.query_row(
                "SELECT mtime, hash FROM idx_files WHERE path = ?1 AND size = ?2",
                params![path, meta.len() as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok())
        })?;
        if known
            .as_ref()
            .is_some_and(|(m, _)| *m == mtime && mtime != RACY)
        {
            unchanged += 1;
            continue;
        }
        let Some((n, changed)) = index_file(db, entry.path(), &path, &key, known.map(|(_, h)| h))?
        else {
            continue;
        };
        if !changed {
            unchanged += 1;
            continue;
        }
        let chunks = n;
        added += 1;
        chunks_total += chunks;
    }
    // Drop files that disappeared from the folder since the last index.
    let removed = db.with(|c| {
        let tx = c.transaction()?;
        let old: Vec<String> = {
            let mut st = tx.prepare("SELECT path FROM idx_files WHERE folder = ?1")?;
            let rows = st.query_map([&key], |r| r.get(0))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let mut n = 0;
        for p in old.iter().filter(|p| !seen.contains(p)) {
            tx.execute("DELETE FROM idx_fts WHERE path = ?1", [p])?;
            tx.execute("DELETE FROM idx_files WHERE path = ?1", [p])?;
            n += 1;
        }
        tx.commit()?;
        Ok(n)
    })?;
    Ok(format!("Indexed {}: {added} new or changed files ({chunks_total} chunks), {unchanged} unchanged, {removed} removed.", folder.display()))
}

/// A change time that cannot be trusted: the file was still being written just now, so
/// another change could carry the same time. Its content is compared instead.
const RACY: i64 = -1;

fn stamp(meta: &std::fs::Metadata) -> i64 {
    let Ok(t) = meta.modified() else { return RACY };
    if t.elapsed().map(|e| e.as_secs() < 3).unwrap_or(true) {
        return RACY;
    }
    t.duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(RACY)
}

/// (Re)index one file. Returns its chunks and whether its content had changed; None when it cannot be read.
fn index_file(
    db: &Db,
    file: &Path,
    path: &str,
    folder: &str,
    known: Option<String>,
) -> Result<Option<(usize, bool)>> {
    let (Ok(meta), Ok((text, _))) = (std::fs::metadata(file), text_of(file)) else {
        return Ok(None);
    };
    let hash = super::text::sha256_hex(text.as_bytes());
    let changed = known.as_deref() != Some(hash.as_str());
    let chunks = chunk(&text);
    db.with(|c| {
        let tx = c.transaction()?;
        if changed {
            tx.execute("DELETE FROM idx_fts WHERE path = ?1", [path])?;
            for (line, body) in &chunks {
                tx.execute("INSERT INTO idx_fts (text, path, folder, line) VALUES (?1, ?2, ?3, ?4)", params![body, path, folder, *line as i64])?;
            }
        }
        tx.execute(
            "INSERT INTO idx_files (path, folder, mtime, size, chunks, hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path) DO UPDATE SET folder = ?2, mtime = ?3, size = ?4, chunks = ?5, hash = ?6",
            params![path, folder, stamp(&meta), meta.len() as i64, chunks.len() as i64, hash],
        )?;
        tx.commit()?;
        Ok(())
    })?;
    Ok(Some((chunks.len(), changed)))
}

/// After Ghost itself changed, moved or deleted a file: bring its index entry up to date
/// at once. Files in no indexed folder are left alone.
pub fn refresh_index(db: &Db, file: &Path) {
    let wanted = file.to_string_lossy().replace('/', "\\").to_lowercase();
    let known: Vec<(String, String)> = db
        .with(|c| {
            let mut st = c.prepare(
                "SELECT path, folder FROM idx_files WHERE lower(replace(path, '/', '\\')) = ?1",
            )?;
            let rows = st.query_map([&wanted], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();
    for (path, folder) in known {
        let done = index_file(db, Path::new(&path), &path, &folder, None);
        if !matches!(done, Ok(Some(_))) && !Path::new(&path).exists() {
            let _ = db.with(|c| {
                c.execute("DELETE FROM idx_fts WHERE path = ?1", [&path])?;
                c.execute("DELETE FROM idx_files WHERE path = ?1", [&path])?;
                Ok(())
            });
        }
    }
}

/// Split into ~1200-character chunks on line boundaries, remembering the first line.
fn chunk(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut start = 1;
    for (i, line) in text.lines().enumerate() {
        if cur.is_empty() {
            start = i + 1;
        }
        cur.push_str(line);
        cur.push('\n');
        if cur.len() >= 1200 {
            out.push((start, std::mem::take(&mut cur)));
        }
    }
    if !cur.trim().is_empty() {
        out.push((start, cur));
    }
    out
}

pub fn search_index(db: &Db, query: &str, folder: Option<&str>) -> Result<String> {
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().count() >= 2)
        .map(|t| format!("\"{}\"", t.replace('"', "")))
        .collect();
    if terms.is_empty() {
        bail!("give some search words");
    }
    let expr = terms.join(" OR ");
    let rows: Vec<(String, i64, String)> = db.with(|c| {
        let mut st = c.prepare(
            "SELECT path, line, snippet(idx_fts, 0, '[', ']', ' … ', 24) FROM idx_fts
             WHERE idx_fts MATCH ?1 AND (?2 IS NULL OR folder = ?2) ORDER BY bm25(idx_fts) LIMIT 8",
        )?;
        let rows = st.query_map(params![expr, folder], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })?;
    if rows.is_empty() {
        let n: i64 =
            db.with(|c| Ok(c.query_row("SELECT COUNT(*) FROM idx_files", [], |r| r.get(0))?))?;
        return Ok(if n == 0 {
            "No folder has been indexed yet; use index_folder first.".into()
        } else {
            "No matches in the indexed folders.".into()
        });
    }
    Ok(rows
        .iter()
        .map(|(p, l, s)| format!("{p}:{l}\n  {}", s.replace('\n', " ")))
        .collect::<Vec<_>>()
        .join("\n"))
}

#[allow(dead_code)]
pub fn indexed_folders(db: &Db) -> Result<Vec<(String, i64)>> {
    db.with(|c| {
        let mut st =
            c.prepare("SELECT folder, COUNT(*) FROM idx_files GROUP BY folder ORDER BY folder")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
}

// ── python_runner ────────────────────────────────────────────────────────────

pub async fn run_python(code: &str, timeout_secs: u64) -> Result<String> {
    let python = tokio::task::spawn_blocking(crate::python_bridge::find_python)
        .await?
        .context("Python is not installed or not on PATH")?;
    let dir = std::env::temp_dir().join(format!("ghost-py-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir)?;
    let script = dir.join("snippet.py");
    std::fs::write(&script, code)?;
    let mut cmd = tokio::process::Command::new(python);
    cmd.arg("-I")
        .arg("-X")
        .arg("utf8")
        .arg(&script)
        .current_dir(&dir)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let result = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output()).await;
    let _ = std::fs::remove_dir_all(&dir);
    let out = result
        .with_context(|| format!("Python timed out after {timeout_secs}s and was stopped"))??;
    let mut text = String::from_utf8_lossy(&out.stdout).trim_end().to_owned();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.trim().is_empty() {
        text.push_str(&format!("\n[stderr]\n{}", err.trim_end()));
    }
    text.push_str(&format!(
        "\n[exit code {}]",
        out.status.code().unwrap_or(-1)
    ));
    if !out.status.success() {
        bail!("{text}");
    }
    Ok(text)
}

mod win {
    use anyhow::Result;
    use std::path::Path;

    /// Recycle a file or folder using modern Windows Shell COM IFileOperation,
    /// replacing the deprecated Win32 SHFileOperationW call.
    pub fn recycle(path: &Path) -> Result<()> {
        crate::winrt_interop::recycle_item(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both walks go several folders at a time: nothing may be missed, named twice or left hanging.
    #[test]
    fn everything_below_a_folder_is_found_once() {
        let d = tmp();
        for a in 0..12 {
            for b in 0..6 {
                let f = d.join(format!("a{a}")).join(format!("b{b}")).join("deep");
                std::fs::create_dir_all(&f).unwrap();
                std::fs::write(
                    f.join("note.TXT"),
                    format!("needle {a} {b}\nother\nneedle again"),
                )
                .unwrap();
            }
        }
        std::fs::write(d.join("big.bin"), vec![0u8; 50_000]).unwrap();
        std::fs::create_dir_all(d.join("a1").join("node_modules")).unwrap();
        std::fs::write(d.join("a1").join("node_modules").join("note.txt"), "needle").unwrap();
        let o = |most: usize| SearchOptions {
            pattern: "needle".into(),
            regex: true,
            case_sensitive: true,
            include: vec!["**/*.txt".into()],
            exclude: vec!["a0/**".into()],
            max_results: most,
            context: 0,
            include_hidden: false,
        };
        let all = search(&d, &o(1_000)).unwrap();
        assert!(
            all.starts_with("132 matches in 66 searched files."),
            "{}",
            &all[..200]
        );
        assert_eq!(all.matches("needle again").count(), 66);
        let order: Vec<&Path> = all
            .lines()
            .filter(|l| l.ends_with("note.TXT"))
            .map(Path::new)
            .collect();
        assert!(
            order.windows(2).all(|w| w[0] < w[1]),
            "in the order of their names"
        );
        let some = search(&d, &o(3)).unwrap();
        assert!(
            some.starts_with("3 matches")
                && some.matches("needle").count() == 3
                && some.contains("stopped after 3"),
            "{some}"
        );
        assert!(search(
            &d.join("big.bin"),
            &SearchOptions {
                include: vec![],
                ..o(5)
            }
        )
        .unwrap()
        .contains("1 file(s) are not text"));
        assert!(find_names(Some(&d), "note", 500, false)
            .unwrap()
            .starts_with("72 found"));
        let largest = find_names(Some(&d), "*", 2, true).unwrap();
        assert!(
            largest.starts_with("73 found") && largest.lines().nth(1).unwrap().contains("big.bin"),
            "{largest}"
        );
        assert!(largest.contains("largest first"));
        std::fs::remove_dir_all(d).ok();
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("ghost-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn search_edit_and_index() {
        let d = tmp();
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        std::fs::write(
            d.join("src").join("main.rs"),
            "fn main() {\r\n    println!(\"hello\");\r\n}\r\n",
        )
        .unwrap();
        std::fs::write(d.join("notes.md"), "Ghost merges GhostFlow.\nHELLO world\n").unwrap();
        std::fs::write(d.join("node_modules").join("x.js"), "hello").unwrap();

        let o = SearchOptions {
            pattern: "hello".into(),
            regex: false,
            case_sensitive: false,
            include: vec![],
            exclude: vec![],
            max_results: 50,
            context: 0,
            include_hidden: false,
        };
        let r = search(&d, &o).unwrap();
        assert!(r.starts_with("2 matches"), "{r}");
        assert!(!r.contains("node_modules"));
        let only_rs = SearchOptions {
            include: vec!["**/*.rs".into()],
            ..o
        };
        assert!(search(&d, &only_rs).unwrap().starts_with("1 matches"));

        let main = d.join("src").join("main.rs");
        assert!(read_lines(&main, 2, Some(2))
            .unwrap()
            .contains("     2:     println!"));
        edit_lines(
            &main,
            2,
            None,
            "    println!(\"नमस्ते\");\n    println!(\"two\");",
        )
        .unwrap();
        let after = std::fs::read_to_string(&main).unwrap();
        assert_eq!(
            after, "fn main() {\r\n    println!(\"नमस्ते\");\r\n    println!(\"two\");\r\n}\r\n",
            "CRLF and trailing newline kept"
        );
        let twice = replace_text(&main, "println", "print", 1)
            .unwrap_err()
            .to_string();
        assert!(
            twice.contains("line(s) 2, 3") && twice.contains("count=2"),
            "{twice}"
        );
        // Wrong indentation, curly quotes and blanks at the end do not stop an edit.
        let said = replace_text(
            &main,
            "println!(\u{201c}two\u{201d});  ",
            "println!(\"three\");",
            1,
        )
        .unwrap();
        assert!(said.contains("     3:     println!(\"three\");"), "{said}");
        // A block given further out than it is goes back in at its own depth.
        let deep = d.join("deep.py");
        std::fs::write(&deep, "def f():\n    if a:\n        b()\n    return 1\n").unwrap();
        replace_text(&deep, "if a:\n    b()", "if a:\n    c()\nelse:\n    d()", 1).unwrap();
        assert_eq!(
            std::fs::read_to_string(&deep).unwrap(),
            "def f():\n    if a:\n        c()\n    else:\n        d()\n    return 1\n"
        );
        std::fs::remove_file(&deep).unwrap();
        let said = replace_text(&main, "fn main() {\n  println!(\"x\");", "y", 1)
            .unwrap_err()
            .to_string();
        assert!(said.contains("nothing was changed"), "{said}");
        replace_text(&main, "println!(\"three\");", "println!(\"two\");", 1).unwrap();
        let far = replace_text(&main, "println!(\"twoo\")", "x", 1)
            .unwrap_err()
            .to_string();
        assert!(
            far.contains("The closest place is") && far.contains("println!(\"two\")"),
            "{far}"
        );
        assert!(read_lines(&d.join("notez.md"), 1, None)
            .unwrap_err()
            .to_string()
            .contains("notes.md"));
        let names = find_names(Some(&d), "main", 10, false).unwrap();
        assert!(
            names.starts_with("1 found") && names.contains("main.rs"),
            "{names}"
        );
        assert!(
            find_names(Some(&d), "*.MD", 10, false)
                .unwrap()
                .contains("notes.md")
                && find_names(Some(&d), "zzz", 10, false)
                    .unwrap()
                    .starts_with("Nothing")
        );
        assert_eq!(
            left_out("fn a() {}\n// ... rest of the code remains unchanged ...\n").map(|l| l.0),
            Some(2)
        );
        assert!(
            left_out("The rest of the day was sunny.\n# Notes\nkeep existing customers happy")
                .is_none()
        );
        replace_text(&main, "\"two\"", "\"2\"", 1).unwrap();
        assert!(std::fs::read_to_string(&main).unwrap().contains("\"2\""));

        let utf16 = d.join("w.txt");
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend("a\r\nb\r\n".encode_utf16().flat_map(|u| u.to_le_bytes()));
        std::fs::write(&utf16, bytes).unwrap();
        edit_lines(&utf16, 1, None, "A").unwrap();
        assert_eq!(
            read_text(&utf16).unwrap(),
            ("A\r\nb\r\n".into(), "utf-16le")
        );

        // Only what was asked for changes, byte for byte.
        let old = d.join("old.txt");
        std::fs::write(&old, b"caf\xE9 OLD \x93q\x94 \x81\r\nnext\nlast").unwrap();
        assert_eq!(read_text(&old).unwrap().1, "windows-1252");
        replace_text(&old, "OLD", "NEW", 1).unwrap();
        assert_eq!(
            std::fs::read(&old).unwrap(),
            b"caf\xE9 NEW \x93q\x94 \x81\r\nnext\nlast"
        );
        edit_lines(&old, 2, None, "caf\u{e9}").unwrap();
        assert_eq!(
            std::fs::read(&old).unwrap(),
            b"caf\xE9 NEW \x93q\x94 \x81\r\ncaf\xE9\r\nlast",
            "a character it already has is written the same way"
        );
        let before = std::fs::read(&old).unwrap();
        assert!(
            replace_text(&old, "NEW", "नया", 1).is_err()
                && replace_text(&old, "NEW", "\u{e8}", 1).is_err()
        );
        assert_eq!(
            std::fs::read(&old).unwrap(),
            before,
            "refused edits write nothing"
        );
        for (name, bytes) in [
            (
                "u8.txt",
                "नमस्ते OLD"
                    .as_bytes()
                    .iter()
                    .copied()
                    .chain([0xE9])
                    .collect::<Vec<u8>>(),
            ),
            ("u16.txt", vec![0xFF, 0xFE, b'O', 0, 0x00, 0xD8, b'L', 0]),
            ("bom.txt", b"\xEF\xBB\xBFOLD \xE9".to_vec()),
        ] {
            let f = d.join(name);
            std::fs::write(&f, &bytes).unwrap();
            assert!(
                read_text(&f).unwrap().1.ends_with("damaged"),
                "{name} can still be read"
            );
            assert!(
                replace_text(&f, "O", "0", 1).is_err() && edit_lines(&f, 1, None, "x").is_err(),
                "{name}"
            );
            assert_eq!(std::fs::read(&f).unwrap(), bytes, "{name} untouched");
            std::fs::remove_file(&f).unwrap();
        }
        // Mixed line endings elsewhere in the file stay as they are.
        std::fs::write(&old, "a\r\nb\nc\r\n").unwrap();
        edit_lines(&old, 1, None, "A").unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"A\r\nb\nc\r\n");
        edit_lines(&old, 4, Some(3), "d").unwrap();
        edit_lines(&old, 2, None, "").unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"A\r\nc\r\nd\r\n");
        std::fs::write(&old, "one").unwrap();
        edit_lines(&old, 2, Some(1), "two").unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"one\ntwo");
        std::fs::remove_file(&old).unwrap();

        // A change in the same second, of the same size, is found.
        let idx = Db::in_memory().unwrap();
        let note = d.join("plan.md");
        std::fs::write(&note, "status draft").unwrap();
        index_folder(&idx, &d, &[]).unwrap();
        std::fs::write(&note, "status final").unwrap();
        index_folder(&idx, &d, &[]).unwrap();
        assert!(search_index(&idx, "final", None)
            .unwrap()
            .contains("plan.md"));
        assert!(!search_index(&idx, "draft", None)
            .unwrap()
            .contains("plan.md"));
        // Ghost's own edit shows up without indexing the folder again.
        replace_text(&note, "final", "approved", 1).unwrap();
        refresh_index(&idx, &note);
        assert!(search_index(&idx, "approved", None)
            .unwrap()
            .contains("plan.md"));
        std::fs::remove_file(&note).unwrap();
        refresh_index(&idx, Path::new(&note.to_string_lossy().to_uppercase()));
        assert!(!search_index(&idx, "approved", None)
            .unwrap()
            .contains("plan.md"));

        let db = Db::in_memory().unwrap();
        let first = index_folder(&db, &d, &[]).unwrap();
        assert!(first.contains("3 new or changed"), "{first}");
        assert!(index_folder(&db, &d, &[])
            .unwrap()
            .contains("0 new or changed files (0 chunks), 3 unchanged"));
        let hit = search_index(&db, "merges GhostFlow", None).unwrap();
        assert!(hit.contains("notes.md:1"), "{hit}");
        std::fs::remove_file(d.join("notes.md")).unwrap();
        assert!(index_folder(&db, &d, &[]).unwrap().contains("1 removed"));
        assert!(search_index(&db, "merges", None)
            .unwrap()
            .starts_with("No matches"));

        copy_path(&d.join("src"), &d.join("src2")).unwrap();
        assert!(copy_path(&d.join("src"), &d.join("src").join("inner")).is_err());
        // Into a folder: under its own name.
        std::fs::write(d.join("one.txt"), "1").unwrap();
        move_path(&d.join("one.txt"), &d.join("src2")).unwrap();
        assert!(d.join("src2").join("one.txt").exists());
        move_path(
            &d.join("src2").join("one.txt"),
            &d.join("src2").join("ONE.txt"),
        )
        .unwrap();
        move_path(&d.join("src2"), &d.join("src3")).unwrap();
        assert!(d.join("src3").join("main.rs").exists());
        assert!(
            recycle(Path::new("C:\\")).is_err(),
            "drive roots are refused"
        );
        std::fs::remove_dir_all(d).ok();
    }
}
