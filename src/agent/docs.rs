//! Pages the agent writes and keeps (GhostDots space pages + GhostFlow deep-research
//! report chapters). Each page is a Markdown file in %APPDATA%\Ghost\pages whose
//! `## ` headings are its sections, so long reports are built and revised one
//! section at a time instead of being rewritten whole.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

const MAX_PAGE: usize = 400_000;

pub fn page_path(dir: &Path, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        bail!("page names are 1-80 characters");
    }
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || " -_.".contains(c))
        || name.starts_with('.')
    {
        bail!("page names use letters, digits, spaces, '-', '_' and '.' only");
    }
    Ok(dir.join("pages").join(format!("{name}.md")))
}

struct Page {
    head: String,
    sections: Vec<(String, String)>,
}

fn parse(text: &str) -> Page {
    let mut head = String::new();
    let mut sections: Vec<(String, String)> = Vec::new();
    for line in text.split_inclusive('\n') {
        if let Some(title) = line.strip_prefix("## ") {
            sections.push((title.trim().to_owned(), String::new()));
        } else if let Some(last) = sections.last_mut() {
            last.1.push_str(line);
        } else {
            head.push_str(line);
        }
    }
    Page { head, sections }
}

fn render(p: &Page) -> String {
    let mut out = p.head.trim_end().to_owned();
    for (title, body) in &p.sections {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("## {title}\n\n{}", body.trim()));
    }
    out.push('\n');
    out
}

fn load(path: &Path, name: &str) -> Result<Page> {
    let text = std::fs::read_to_string(path).with_context(|| format!("no page named {name:?}"))?;
    Ok(parse(&text))
}

fn save(path: &Path, page: &Page) -> Result<()> {
    let text = render(page);
    if text.len() > MAX_PAGE {
        bail!(
            "page would exceed {} KB; split it into several pages",
            MAX_PAGE / 1000
        );
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("md.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn find(page: &Page, title: &str) -> Option<usize> {
    let want = title.trim().to_lowercase();
    page.sections
        .iter()
        .position(|(t, _)| t.to_lowercase() == want)
}

pub fn list(dir: &Path) -> Result<Vec<(String, usize, u64)>> {
    let Ok(entries) = std::fs::read_dir(dir.join("pages")) else {
        return Ok(vec![]);
    };
    let mut out: Vec<(String, usize, u64)> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("md"))
        .filter_map(|e| {
            let name = e.path().file_stem()?.to_string_lossy().into_owned();
            let text = std::fs::read_to_string(e.path()).ok()?;
            Some((name, parse(&text).sections.len(), text.len() as u64))
        })
        .collect();
    out.sort();
    Ok(out)
}

pub fn read(dir: &Path, name: &str, section: Option<&str>) -> Result<String> {
    let path = page_path(dir, name)?;
    match section {
        None => std::fs::read_to_string(&path).with_context(|| format!("no page named {name:?}")),
        Some(s) => {
            let page = load(&path, name)?;
            let i =
                find(&page, s).with_context(|| format!("page {name:?} has no section {s:?}"))?;
            Ok(format!(
                "## {}\n\n{}",
                page.sections[i].0,
                page.sections[i].1.trim()
            ))
        }
    }
}

pub fn outline(dir: &Path, name: &str) -> Result<String> {
    let page = load(&page_path(dir, name)?, name)?;
    if page.sections.is_empty() {
        return Ok(format!("{name}: no sections yet"));
    }
    Ok(page
        .sections
        .iter()
        .enumerate()
        .map(|(i, (t, b))| format!("{}. {t} ({} words)", i + 1, b.split_whitespace().count()))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// mode: "replace" (create or overwrite the section) or "append" (add to its end).
pub fn write_section(
    dir: &Path,
    name: &str,
    title: &str,
    content: &str,
    mode: &str,
) -> Result<String> {
    let title = title.trim();
    if title.is_empty() || title.contains('\n') || title.chars().count() > 120 {
        bail!("section titles are one line of 1-120 characters");
    }
    let path = page_path(dir, name)?;
    let mut page = if path.exists() {
        load(&path, name)?
    } else {
        Page {
            head: format!("# {}\n", name.trim()),
            sections: vec![],
        }
    };
    let body = content.replace("\r\n", "\n");
    let body = body
        .lines()
        .map(|l| {
            if l.starts_with("## ") {
                format!("#{l}")
            } else {
                l.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let verb = match (find(&page, title), mode) {
        (Some(i), "append") => {
            page.sections[i].1 = format!("{}\n\n{}", page.sections[i].1.trim_end(), body.trim());
            "Appended to"
        }
        (Some(i), _) => {
            page.sections[i].1 = body;
            "Rewrote"
        }
        (None, _) => {
            page.sections.push((title.to_owned(), body));
            "Added"
        }
    };
    save(&path, &page)?;
    Ok(format!(
        "{verb} section \"{title}\" of page \"{}\" ({}).",
        name.trim(),
        path.display()
    ))
}

pub fn delete_section(dir: &Path, name: &str, title: &str) -> Result<String> {
    let path = page_path(dir, name)?;
    let mut page = load(&path, name)?;
    let i =
        find(&page, title).with_context(|| format!("page {name:?} has no section {title:?}"))?;
    let (t, _) = page.sections.remove(i);
    save(&path, &page)?;
    Ok(format!("Deleted section \"{t}\"."))
}

/// Put sections in the given order; sections not named keep their relative order at the end.
pub fn reorder(dir: &Path, name: &str, order: &[String]) -> Result<String> {
    let path = page_path(dir, name)?;
    let mut page = load(&path, name)?;
    let mut rest = std::mem::take(&mut page.sections);
    for t in order {
        let want = t.trim().to_lowercase();
        let i = rest
            .iter()
            .position(|(x, _)| x.to_lowercase() == want)
            .with_context(|| format!("no section {t:?}"))?;
        page.sections.push(rest.remove(i));
    }
    page.sections.extend(rest);
    save(&path, &page)?;
    outline(dir, name)
}

/// Seed/update Ghost's curated built-in Automation Playbook knowledge page (verified patterns only).
pub fn ensure_automation_playbook(dir: &Path) {
    const NAME: &str = "Automation Playbook";
    // v3: one tool for working apps (`desktop`), the old mouse and UIA tools are gone.
    const VER: &str = "<!-- ghost-playbook:v3 -->";
    if let Ok(existing) = read(dir, NAME, None) {
        if existing.contains(VER) {
            return;
        }
    }
    let _ = write_section(
        dir,
        NAME,
        "Component Selection",
        &format!(
            "{VER}\n\
            - **Native Windows & Store Apps**: Use `app_launch` (`WhatsApp`, `Microsoft Store`, `Spotify`, `.exe`, or protocol URI like `ms-windows-store:`), verify with `list_windows`/`window_verify`, bring forward via `focus_window`, then work it with the one tool for apps: `desktop` action='read' (numbered controls), then action='act' on those numbers.\n\
            - **Web Pages, YouTube & Connected Browser**: in GhostTab call `browser_navigate` (or `browser_attach` to connect to an open debugging browser on port 9222), then `browser_snapshot`, then `browser_action` (`ref`, CSS/Shadow `selector`, or `text:`!), and verify via `browser_text`/`browser_snapshot`.\n\
            - **Windows Audio Volume**: Use `system_volume` (`action=\"set\"`, `level=20`) and verify the reported level.\n\
            - **Background & Scheduled Tasks**: Use `schedule_task`, `autopilot_start`, or `ghost_flow_start`; inspect via `list_tasks` and stop via `cancel_task`.\n\
            - **Learning & Memory**: Reinforce only verified outcomes or explicitly approved playbooks (`verified_patterns` / `rl_policy`); isolate repeated failures into `rl_pitfalls`."
        ),
        "replace",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_round_trip() {
        let dir = std::env::temp_dir().join(format!("ghost-pages-{}", uuid::Uuid::new_v4()));
        assert!(page_path(&dir, "../evil").is_err());
        write_section(&dir, "Rust report", "Summary", "Rust is fast.", "replace").unwrap();
        write_section(
            &dir,
            "Rust report",
            "Sources",
            "[1] rust-lang.org",
            "replace",
        )
        .unwrap();
        write_section(&dir, "Rust report", "Summary", "And safe.", "append").unwrap();
        write_section(
            &dir,
            "Rust report",
            "Body",
            "## sneaky heading\ntext",
            "replace",
        )
        .unwrap();
        let o = outline(&dir, "Rust report").unwrap();
        assert!(o.starts_with("1. Summary"), "{o}");
        assert_eq!(
            read(&dir, "Rust report", Some("summary")).unwrap(),
            "## Summary\n\nRust is fast.\n\nAnd safe."
        );
        assert!(
            read(&dir, "Rust report", Some("Body"))
                .unwrap()
                .contains("### sneaky heading"),
            "nested headings can't split sections"
        );
        reorder(&dir, "Rust report", &["Sources".into()]).unwrap();
        assert!(outline(&dir, "Rust report")
            .unwrap()
            .starts_with("1. Sources"));
        delete_section(&dir, "Rust report", "Body").unwrap();
        assert_eq!(
            list(&dir).unwrap(),
            vec![(
                "Rust report".to_owned(),
                2,
                std::fs::metadata(page_path(&dir, "Rust report").unwrap())
                    .unwrap()
                    .len()
            )]
        );
        std::fs::remove_dir_all(dir).ok();
    }
}
