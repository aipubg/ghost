//! Request helpers modelled on coding assistants, written for Ghost:
//!   * Custom slash commands: %APPDATA%\Ghost\commands\NAME.md holds a prompt;
//!     `/NAME some text` runs it with `$ARGUMENTS` (and `$1`…`$9`) filled in.
//!   * @file mentions: `@C:\path\file.txt` or `@"C:\path with spaces\a.md"` attaches
//!     the file's text (or a folder's listing) to the request.
//!   * Answer styles: a short instruction added to the system prompt.

use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Command {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub prompt: String,
}

pub fn dir_of(dir: &Path) -> PathBuf {
    dir.join("commands")
}

pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 32
        && n.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && n.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn parse(name: &str, text: &str) -> Command {
    let text = text.trim_start_matches('\u{feff}');
    let mut description = String::new();
    let mut body = text;
    if let Some(rest) = text.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            for line in rest[..end].lines() {
                if let Some(d) = line.trim().strip_prefix("description:") {
                    description = d.trim().trim_matches('"').to_owned();
                }
            }
            body = rest[end + 4..].trim_start_matches(['\r', '\n']);
        }
    }
    Command {
        name: name.to_owned(),
        description,
        prompt: body.trim().to_owned(),
    }
}

pub fn list(dir: &Path) -> Vec<Command> {
    let mut v: Vec<Command> = std::fs::read_dir(dir_of(dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("md") {
                return None;
            }
            let name = p.file_stem()?.to_str()?.to_lowercase();
            if !valid_name(&name) {
                return None;
            }
            Some(parse(&name, &std::fs::read_to_string(&p).ok()?))
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

pub fn save(dir: &Path, c: &Command) -> Result<()> {
    let name = c.name.trim().trim_start_matches('/').to_lowercase();
    if !valid_name(&name) {
        bail!("name: lowercase letters, digits, - and _ (start with a letter, max 32)");
    }
    if super::workflow::BUILTIN.iter().any(|(n, _)| *n == name)
        || matches!(name.as_str(), "flow" | "feedback" | "learning")
    {
        bail!("/{name} is a built-in workflow");
    }
    if c.prompt.trim().is_empty() {
        bail!("the prompt is empty");
    }
    let d = dir_of(dir);
    std::fs::create_dir_all(&d)?;
    let desc = c.description.replace('\n', " ");
    let text = if desc.trim().is_empty() {
        format!("{}\n", c.prompt.trim())
    } else {
        format!(
            "---\ndescription: {}\n---\n{}\n",
            desc.trim(),
            c.prompt.trim()
        )
    };
    std::fs::write(d.join(format!("{name}.md")), text)?;
    Ok(())
}

/// Delete a command (its file goes to the Recycle Bin).
pub fn delete(dir: &Path, name: &str) -> Result<()> {
    let p = dir_of(dir).join(format!(
        "{}.md",
        name.trim().trim_start_matches('/').to_lowercase()
    ));
    if !p.is_file() {
        bail!("no command /{name}");
    }
    super::files::recycle(&p)?;
    Ok(())
}

/// The prompt with `$ARGUMENTS` and `$1`…`$9` filled in, and whether it had any. What the
/// user wrote goes in as it is: "$100" in it is a price, and so is one in the prompt.
fn fill(prompt: &str, args: &str) -> (String, bool) {
    let words: Vec<&str> = args.split_whitespace().collect();
    let mut out = String::with_capacity(prompt.len() + args.len());
    let mut filled = false;
    let mut rest = prompt;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let mut next = after.chars();
        let digit = next.next().and_then(|c| c.to_digit(10)).filter(|d| *d > 0);
        // "$10" and "$5.99" are amounts; "$1." ends a sentence.
        let more = match (next.next(), next.next()) {
            (Some(c), _) if c.is_ascii_digit() => true,
            (Some('.' | ','), Some(c)) => c.is_ascii_digit(),
            _ => false,
        };
        if let Some(tail) = after.strip_prefix("ARGUMENTS") {
            out.push_str(args);
            (rest, filled) = (tail, true);
        } else if let Some(n) = digit.filter(|_| !more) {
            out.push_str(words.get(n as usize - 1).copied().unwrap_or(""));
            (rest, filled) = (&after[1..], true);
        } else {
            out.push('$');
            rest = after;
        }
    }
    out.push_str(rest);
    (out, filled)
}

/// `/name args` → the command's prompt with arguments filled in; None if not a command.
pub fn expand(dir: &Path, request: &str) -> Option<String> {
    let rest = request.trim().strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let name = name.to_lowercase();
    if !valid_name(&name) {
        return None;
    }
    let p = dir_of(dir).join(format!("{name}.md"));
    let cmd = parse(&name, &std::fs::read_to_string(p).ok()?);
    let args = args.trim();
    let (mut out, filled) = fill(&cmd.prompt, args);
    if !filled && !args.is_empty() {
        out.push_str("\n\n");
        out.push_str(args);
    }
    Some(out)
}

// ── @file mentions ───────────────────────────────────────────────────────────

const ATTACH_BUDGET: usize = 40_000;
const MAX_FILE: u64 = 400_000;

/// Paths mentioned as `@C:\…` or `@"C:\… with spaces"`.
pub fn mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'@' && (i == 0 || b[i - 1].is_ascii_whitespace() || b[i - 1] == b'(') {
            let rest = &text[i + 1..];
            if let Some(q) = rest.strip_prefix('"') {
                if let Some(end) = q.find('"') {
                    out.push(q[..end].to_owned());
                    i += end + 3;
                    continue;
                }
            } else {
                let token: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
                let token = token
                    .trim_end_matches([',', '.', ';', ')', '!', '?'])
                    .to_owned();
                let is_path = token.len() > 3
                    && (token.as_bytes()[1] == b':'
                        && (token.as_bytes()[2] == b'\\' || token.as_bytes()[2] == b'/')
                        || token.starts_with("\\\\"));
                if is_path {
                    i += 1 + token.len();
                    out.push(token);
                    continue;
                }
            }
        }
        i += 1;
    }
    out.dedup();
    out
}

/// Text to append for the files and folders mentioned in `text` (empty when none).
pub fn attachments(text: &str) -> String {
    let mut budget = ATTACH_BUDGET;
    let mut parts = Vec::new();
    for m in mentions(text) {
        let p = Path::new(&m);
        if p.is_dir() {
            let mut names: Vec<String> = std::fs::read_dir(p)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    if e.path().is_dir() {
                        n + "\\"
                    } else {
                        n
                    }
                })
                .collect();
            names.sort();
            let total = names.len();
            names.truncate(200);
            let listing = format!(
                "<folder path=\"{m}\" entries=\"{total}\">\n{}\n</folder>",
                names.join("\n")
            );
            if listing.len() <= budget {
                budget -= listing.len();
                parts.push(listing);
            }
        } else if p.is_file() {
            let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(u64::MAX);
            let text = if size <= MAX_FILE {
                std::fs::read(p)
                    .ok()
                    .and_then(|b| String::from_utf8(b).ok())
            } else {
                None
            };
            match text {
                Some(t) if t.len() <= budget => { budget -= t.len(); parts.push(format!("<file path=\"{m}\">\n{t}\n</file>")); }
                Some(_) => parts.push(format!("<file path=\"{m}\">(too long to attach; read it with read_lines)</file>")),
                None => parts.push(format!("<file path=\"{m}\">(not a text file or larger than 400 KB; use tools to open it)</file>")),
            }
        } else {
            parts.push(format!(
                "<missing path=\"{m}\">(no such file or folder)</missing>"
            ));
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("\n\nFiles the user attached with @:\n{}", parts.join("\n"))
    }
}

/// Everything Ghost does to a request before the agent sees it.
pub fn prepare(dir: &Path, request: &str) -> String {
    if matches!(
        request.split_whitespace().next(),
        Some("/feedback" | "/learning")
    ) {
        return request.to_owned();
    }
    let base = expand(dir, request).unwrap_or_else(|| request.to_owned());
    let extra = attachments(&base);
    base + &extra
}

// ── Answer styles ────────────────────────────────────────────────────────────

pub const STYLES: &[(&str, &str)] = &[
    ("normal", ""),
    ("concise", "Answer as briefly as possible: the answer first, no preamble, short bullets only when needed."),
    ("explanatory", "Explain step by step in plain words, with a small example; say why, not only what."),
    ("formal", "Use a formal, professional tone suitable for work email and documents."),
    ("hinglish", "Reply in Hinglish (Hindi in Latin script mixed with simple English), friendly and practical."),
];

pub fn style_block(style: &str) -> String {
    match STYLES.iter().find(|(n, _)| *n == style) {
        Some((_, text)) if !text.is_empty() => format!("\n\n## Answer style\n{text}"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_expand() {
        let dir = std::env::temp_dir().join(format!("ghost-cmd-{}", uuid::Uuid::new_v4()));
        assert!(
            save(
                &dir,
                &Command {
                    name: "research".into(),
                    description: String::new(),
                    prompt: "x".into()
                }
            )
            .is_err(),
            "built-in names are reserved"
        );
        assert!(save(
            &dir,
            &Command {
                name: "Bad Name".into(),
                description: String::new(),
                prompt: "x".into()
            }
        )
        .is_err());
        save(
            &dir,
            &Command {
                name: "/tweet".into(),
                description: "Draft a tweet".into(),
                prompt: "Write a tweet about $ARGUMENTS in Hinglish.".into(),
            },
        )
        .unwrap();
        save(
            &dir,
            &Command {
                name: "greet".into(),
                description: String::new(),
                prompt: "Say hi to $1 from $2.".into(),
            },
        )
        .unwrap();
        save(
            &dir,
            &Command {
                name: "summary".into(),
                description: String::new(),
                prompt: "Summarise my day.".into(),
            },
        )
        .unwrap();
        let all = list(&dir);
        assert_eq!(
            all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["greet", "summary", "tweet"]
        );
        assert_eq!(all[2].description, "Draft a tweet");
        assert_eq!(
            expand(&dir, "/tweet Rust 2.0").unwrap(),
            "Write a tweet about Rust 2.0 in Hinglish."
        );
        assert_eq!(
            expand(&dir, "/greet Zero Delhi").unwrap(),
            "Say hi to Zero from Delhi."
        );
        assert_eq!(
            expand(&dir, "/summary focus on work").unwrap(),
            "Summarise my day.\n\nfocus on work"
        );
        assert!(expand(&dir, "/nothing here").is_none());
        assert!(expand(&dir, "plain text").is_none());
        delete(&dir, "greet").unwrap();
        assert!(expand(&dir, "/greet a b").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prices_are_not_places_to_fill_in() {
        assert_eq!(
            fill("Find $ARGUMENTS", "a phone under $100"),
            ("Find a phone under $100".into(), true)
        );
        assert_eq!(
            fill("Find $1 under $100 or $5.99.", "shoes"),
            ("Find shoes under $100 or $5.99.".into(), true)
        );
        assert_eq!(
            fill("From $2 to $1. Then $3!", "Pune Delhi"),
            ("From Delhi to Pune. Then !".into(), true)
        );
        assert_eq!(fill("It costs $", "x"), ("It costs $".into(), false));
        assert_eq!(fill("₹500 या $१", "x"), ("₹500 या $१".into(), false));
    }

    #[test]
    fn file_mentions() {
        assert_eq!(
            mentions(r#"read @E:\a\b.txt, and @"C:\My Docs\x.md" but not me@mail.com"#),
            vec![r"E:\a\b.txt", r"C:\My Docs\x.md"]
        );
        let dir = std::env::temp_dir().join(format!("ghost-at-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("plan.md");
        std::fs::write(&f, "Launch on Friday").unwrap();
        let req = format!(
            "check @{} and @{}",
            f.display(),
            dir.join("nope.txt").display()
        );
        let out = prepare(&dir, &req);
        assert!(out.contains("Launch on Friday") && out.contains("no such file"));
        let folder = prepare(&dir, &format!("what is in @\"{}\"", dir.display()));
        assert!(folder.contains("plan.md") && folder.contains("<folder"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn styles() {
        assert_eq!(style_block("normal"), "");
        assert!(style_block("hinglish").contains("Hinglish"));
        assert_eq!(style_block("unknown"), "");
    }
}
