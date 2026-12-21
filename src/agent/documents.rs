//! Files that are not plain text: read as text, and written so that they really open.
//!
//! Word, Excel, PowerPoint, OpenDocument, EPUB, RTF and PDF are read by Ghost itself, with nothing
//! to install. Writing takes Markdown (Word, PowerPoint, PDF) or a table (Excel).

use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::Path;

use super::text::{decode_entities, html_to_text};

const MAX_FILE: u64 = 80 * 1024 * 1024;
const MAX_PART: u64 = 120 * 1024 * 1024;

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn is_picture(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "png" | "jpg" | "jpeg" | "bmp" | "gif" | "tif" | "tiff" | "webp" | "heic"
    )
}

/// Endings whose files cannot be made by writing text into them.
pub fn written_as_document(path: &Path) -> bool {
    matches!(extension(path).as_str(), "docx" | "xlsx" | "pptx" | "pdf")
}

/// Why plain text must not be written under this name, if so.
pub fn not_a_text_name(path: &Path) -> Option<String> {
    let e = extension(path);
    let instead = match e.as_str() {
        "doc" | "rtf" | "odt" => "write a .docx instead",
        "xls" | "xlsm" | "ods" => "write a .xlsx instead",
        "ppt" | "odp" => "write a .pptx instead",
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "tif" | "tiff" | "heic" => {
            "a picture has to be drawn by a program (run_python, a screenshot, an .svg file)"
        }
        "mp3" | "wav" | "m4a" | "ogg" | "flac" | "mp4" | "mkv" | "avi" | "mov" | "webm" => {
            "sound and video have to be made by a program"
        }
        "zip" | "7z" | "rar" | "gz" | "tar" => "make the archive with run_shell (Compress-Archive)",
        "exe" | "dll" | "msi" | "lnk" | "db" | "sqlite" | "pyc" | "class" | "jar" => {
            "it has to be built by a program"
        }
        _ => return None,
    };
    Some(format!(
        "A .{e} file made from plain text would not open. Nothing was written: {instead}."
    ))
}

// ── ZIP ──────────────────────────────────────────────────────────────────────

struct Zip {
    data: Vec<u8>,
    entries: Vec<(String, u16, usize, usize, bool)>,
}

fn u16_at(b: &[u8], i: usize) -> usize {
    b.get(i..i + 2)
        .map_or(0, |s| u16::from_le_bytes([s[0], s[1]]) as usize)
}

fn u32_at(b: &[u8], i: usize) -> usize {
    b.get(i..i + 4)
        .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
}

impl Zip {
    fn open(data: Vec<u8>) -> Result<Self> {
        let from = data.len().saturating_sub(66_000);
        let end = (from..data.len().saturating_sub(21))
            .rev()
            .find(|i| data[*i..].starts_with(b"PK\x05\x06"))
            .context("the file is damaged or incomplete (no end of archive)")?;
        let (count, mut at) = (u16_at(&data, end + 10), u32_at(&data, end + 16));
        let mut entries = Vec::new();
        for _ in 0..count {
            if !data.get(at..).is_some_and(|d| d.starts_with(b"PK\x01\x02")) {
                break;
            }
            let (n, x, c) = (
                u16_at(&data, at + 28),
                u16_at(&data, at + 30),
                u16_at(&data, at + 32),
            );
            let name = data
                .get(at + 46..at + 46 + n)
                .map(|s| String::from_utf8_lossy(s).replace('\\', "/"))
                .unwrap_or_default();
            entries.push((
                name,
                u16_at(&data, at + 10) as u16,
                u32_at(&data, at + 20),
                u32_at(&data, at + 42),
                u16_at(&data, at + 8) & 1 == 1,
            ));
            at += 46 + n + x + c;
        }
        Ok(Self { data, entries })
    }

    fn has(&self, name: &str) -> bool {
        self.entries.iter().any(|e| e.0.eq_ignore_ascii_case(name))
    }

    fn bytes(&self, name: &str) -> Option<Vec<u8>> {
        let (_, method, size, at, locked) = self
            .entries
            .iter()
            .find(|e| e.0.eq_ignore_ascii_case(name))?;
        if *locked {
            return None;
        }
        let start = at + 30 + u16_at(&self.data, at + 26) + u16_at(&self.data, at + 28);
        let raw = self.data.get(start..(start + size).min(self.data.len()))?;
        match method {
            0 => Some(raw.to_vec()),
            8 => {
                let mut out = Vec::new();
                let _ = flate2::read::DeflateDecoder::new(raw)
                    .take(MAX_PART)
                    .read_to_end(&mut out);
                Some(out)
            }
            _ => None,
        }
    }

    fn text(&self, name: &str) -> Option<String> {
        let b = self.bytes(name)?;
        if b.starts_with(&[0xFF, 0xFE]) {
            let units: Vec<u16> = b[2..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return Some(String::from_utf16_lossy(&units));
        }
        Some(
            String::from_utf8_lossy(b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&b)).into_owned(),
        )
    }

    /// The parts of a folder in the order of their numbers: slide2 before slide10.
    fn numbered(&self, prefix: &str) -> Vec<String> {
        let mut v: Vec<(u32, String)> = self
            .entries
            .iter()
            .filter(|e| e.0.starts_with(prefix) && e.0.ends_with(".xml"))
            .map(|e| {
                (
                    e.0[prefix.len()..]
                        .chars()
                        .take_while(char::is_ascii_digit)
                        .collect::<String>()
                        .parse()
                        .unwrap_or(0),
                    e.0.clone(),
                )
            })
            .collect();
        v.sort();
        v.into_iter().map(|(_, n)| n).collect()
    }

    /// Relation id → part it leads to, for one part.
    fn relations(&self, part: &str) -> HashMap<String, String> {
        let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
        let mut out = HashMap::new();
        let Some(x) = self.text(&format!("{dir}/_rels/{file}.rels")) else {
            return out;
        };
        let mut xml = Xml::new(&x);
        while let Some(t) = xml.next() {
            if let Tok::Open("Relationship", attrs, _) = t {
                let (Some(id), Some(target)) = (attr(attrs, "Id"), attr(attrs, "Target")) else {
                    continue;
                };
                let full = if let Some(abs) = target.strip_prefix('/') {
                    abs.to_owned()
                } else {
                    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
                    for p in target.split('/') {
                        match p {
                            ".." => {
                                parts.pop();
                            }
                            "." | "" => {}
                            p => parts.push(p),
                        }
                    }
                    parts.join("/")
                };
                out.insert(id, full);
            }
        }
        out
    }
}

fn zip_of(parts: &[(&str, String)]) -> Vec<u8> {
    let (mut out, mut dir) = (Vec::new(), Vec::new());
    for (name, text) in parts {
        let raw = text.as_bytes();
        let mut crc = flate2::Crc::new();
        crc.update(raw);
        let mut enc =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = enc.write_all(raw);
        let packed = enc.finish().unwrap_or_default();
        let at = out.len() as u32;
        let mut head = Vec::new();
        for v in [20u16, 0x0800, 8, 0, 0x21] {
            head.extend(v.to_le_bytes());
        }
        for v in [crc.sum(), packed.len() as u32, raw.len() as u32] {
            head.extend(v.to_le_bytes());
        }
        head.extend((name.len() as u16).to_le_bytes());
        head.extend(0u16.to_le_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&head);
        out.extend(name.as_bytes());
        out.extend(&packed);
        dir.extend(b"PK\x01\x02");
        dir.extend(20u16.to_le_bytes());
        dir.extend(&head);
        dir.extend([0u8; 10]);
        dir.extend(at.to_le_bytes());
        dir.extend(name.as_bytes());
    }
    let at = out.len() as u32;
    out.extend(&dir);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend((parts.len() as u16).to_le_bytes());
    out.extend((parts.len() as u16).to_le_bytes());
    out.extend((dir.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0u8; 2]);
    out
}

// ── XML ──────────────────────────────────────────────────────────────────────

enum Tok<'a> {
    /// Name without its prefix, attributes, whether it closes itself.
    Open(&'a str, &'a str, bool),
    Close(&'a str),
    Text(String),
}

struct Xml<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Xml<'a> {
    fn new(s: &'a str) -> Self {
        Self { s, i: 0 }
    }
}

impl<'a> Iterator for Xml<'a> {
    type Item = Tok<'a>;

    fn next(&mut self) -> Option<Tok<'a>> {
        loop {
            let rest = self.s.get(self.i..)?;
            if rest.is_empty() {
                return None;
            }
            if let Some(r) = rest.strip_prefix("<![CDATA[") {
                let n = r.find("]]>").unwrap_or(r.len());
                self.i += 9 + n + 3;
                return Some(Tok::Text(r[..n].to_owned()));
            }
            if rest.starts_with("<!--") {
                self.i += rest.find("-->")? + 3;
                continue;
            }
            if rest.starts_with('<') {
                // A ">" may stand inside a quoted value.
                let (mut quote, mut end) = (None, None);
                for (k, c) in rest.char_indices() {
                    match (quote, c) {
                        (None, '>') => {
                            end = Some(k);
                            break;
                        }
                        (None, '"' | '\'') => quote = Some(c),
                        (Some(q), c) if q == c => quote = None,
                        _ => {}
                    }
                }
                let end = end?;
                self.i += end + 1;
                let inner = &rest[1..end];
                if inner.starts_with(['?', '!']) {
                    continue;
                }
                let local = |n: &'a str| n.rsplit(':').next().unwrap_or(n);
                if let Some(name) = inner.strip_prefix('/') {
                    return Some(Tok::Close(local(name.trim())));
                }
                let closed = inner.ends_with('/');
                let inner = inner.trim_end_matches('/');
                let cut = inner.find(char::is_whitespace).unwrap_or(inner.len());
                return Some(Tok::Open(local(&inner[..cut]), &inner[cut..], closed));
            }
            let n = rest.find('<').unwrap_or(rest.len());
            self.i += n;
            return Some(Tok::Text(decode_entities(&rest[..n])));
        }
    }
}

fn attr(attrs: &str, want: &str) -> Option<String> {
    let mut rest = attrs;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let q = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let end = after[1..].find(q)? + 1;
        if name == want || name.rsplit(':').next() == Some(want) {
            return Some(decode_entities(&after[1..end]));
        }
        rest = &after[end + 1..];
    }
    None
}

// ── Word ─────────────────────────────────────────────────────────────────────

fn table_text(rows: &[Vec<String>]) -> String {
    let wide = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = String::new();
    for (n, r) in rows.iter().enumerate() {
        let mut cells: Vec<String> = r
            .iter()
            .map(|c| c.replace('\n', " / ").replace('|', "\\|"))
            .collect();
        cells.resize(wide, String::new());
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
        if n == 0 && rows.len() > 1 {
            out.push_str(&format!("|{}\n", " --- |".repeat(wide)));
        }
    }
    out.trim_end().to_owned()
}

struct WordNumbers {
    /// numId → level → (is a number, not a bullet)
    counted: HashMap<(String, usize), bool>,
    at: HashMap<(String, usize), usize>,
}

impl WordNumbers {
    fn load(zip: &Zip) -> Self {
        let mut out = Self {
            counted: HashMap::new(),
            at: HashMap::new(),
        };
        let Some(x) = zip.text("word/numbering.xml") else {
            return out;
        };
        let mut abstracts: HashMap<String, HashMap<usize, bool>> = HashMap::new();
        let (mut current, mut level, mut num) = (String::new(), 0usize, String::new());
        for t in Xml::new(&x) {
            let Tok::Open(name, attrs, _) = t else {
                continue;
            };
            match name {
                "abstractNum" => current = attr(attrs, "abstractNumId").unwrap_or_default(),
                "lvl" => {
                    level = attr(attrs, "ilvl")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0)
                }
                "numFmt" => {
                    let fmt = attr(attrs, "val").unwrap_or_default();
                    abstracts
                        .entry(current.clone())
                        .or_default()
                        .insert(level, fmt != "bullet" && fmt != "none");
                }
                "num" => num = attr(attrs, "numId").unwrap_or_default(),
                "abstractNumId" => {
                    let id = attr(attrs, "val").unwrap_or_default();
                    for (l, counted) in abstracts.get(&id).into_iter().flatten() {
                        out.counted.insert((num.clone(), *l), *counted);
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn mark(&mut self, id: &str, level: usize) -> String {
        let indent = "  ".repeat(level);
        if !self
            .counted
            .get(&(id.to_owned(), level))
            .copied()
            .unwrap_or(false)
        {
            return format!("{indent}- ");
        }
        let n = self.at.entry((id.to_owned(), level)).or_insert(0);
        *n += 1;
        let n = *n;
        self.at.retain(|(i, l), _| i != id || *l <= level);
        format!("{indent}{n}. ")
    }
}

#[derive(Default)]
struct Para {
    text: String,
    style: String,
    num: String,
    level: usize,
    outline: Option<usize>,
}

/// Paragraphs, lists and tables of one Word part.
fn word_part(x: &str, styles: &HashMap<String, usize>, numbers: &mut WordNumbers) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut paras: Vec<Para> = Vec::new();
    let mut tables: Vec<(Vec<Vec<String>>, Vec<String>, Vec<String>)> = Vec::new();
    let (mut in_text, mut in_run, mut skip) = (false, 0usize, 0usize);
    for t in Xml::new(x) {
        match t {
            Tok::Open("Fallback" | "delText" | "instrText", _, false) => skip += 1,
            Tok::Close("Fallback" | "delText" | "instrText") => skip = skip.saturating_sub(1),
            _ if skip > 0 => {}
            Tok::Open("p", _, closed) => {
                if !closed {
                    paras.push(Para::default());
                }
            }
            Tok::Open("r", _, false) => in_run += 1,
            Tok::Close("r") => in_run = in_run.saturating_sub(1),
            Tok::Open("t", _, false) => in_text = true,
            Tok::Close("t") => in_text = false,
            Tok::Text(s) if in_text => {
                if let Some(p) = paras.last_mut() {
                    p.text.push_str(&s);
                }
            }
            Tok::Open("tbl", ..) => tables.push(Default::default()),
            Tok::Close("tc") => {
                if let Some(t) = tables.last_mut() {
                    let cell = std::mem::take(&mut t.2).join("\n");
                    t.1.push(cell);
                }
            }
            Tok::Close("tr") => {
                if let Some(t) = tables.last_mut() {
                    let row = std::mem::take(&mut t.1);
                    t.0.push(row);
                }
            }
            Tok::Close("tbl") => {
                if let Some((rows, ..)) = tables.pop() {
                    let text = table_text(&rows);
                    match tables.last_mut() {
                        Some(t) => t.2.push(text),
                        None => out.push(text),
                    }
                }
            }
            Tok::Open(name, attrs, _) => {
                let Some(p) = paras.last_mut() else { continue };
                let val = || attr(attrs, "val").unwrap_or_default();
                match name {
                    "tab" if in_run > 0 => p.text.push('\t'),
                    "br" | "cr" if in_run > 0 => p.text.push('\n'),
                    "noBreakHyphen" => p.text.push('-'),
                    "footnoteReference" | "endnoteReference" => p
                        .text
                        .push_str(&format!("[note {}]", attr(attrs, "id").unwrap_or_default())),
                    "pStyle" => p.style = val(),
                    "numId" => p.num = val(),
                    "ilvl" => p.level = val().parse().unwrap_or(0),
                    "outlineLvl" => p.outline = val().parse().ok().filter(|l| *l < 9),
                    _ => {}
                }
            }
            Tok::Close("p") => {
                let Some(p) = paras.pop() else { continue };
                // A text box inside a paragraph: its words belong to that paragraph.
                if !paras.is_empty() && tables.is_empty() {
                    if let Some(outer) = paras.last_mut() {
                        if !p.text.trim().is_empty() {
                            outer.text.push_str(&format!("\n{}\n", p.text.trim()));
                        }
                        continue;
                    }
                }
                let text = p.text.trim().to_owned();
                if text.is_empty() {
                    continue;
                }
                let heading = styles.get(&p.style).copied().or(p.outline.map(|l| l + 1));
                let line = match heading {
                    Some(l) => format!("{} {text}", "#".repeat(l.clamp(1, 6))),
                    None if !p.num.is_empty() && p.num != "0" => {
                        format!("{}{text}", numbers.mark(&p.num, p.level.min(8)))
                    }
                    None => text,
                };
                match tables.last_mut() {
                    Some(t) => t.2.push(line.trim_start_matches(['#', ' ']).to_owned()),
                    None => out.push(line),
                }
            }
            _ => {}
        }
    }
    out
}

fn docx(zip: &Zip) -> Result<String> {
    let main = zip
        .relations("_rels/x")
        .into_values()
        .find(|t| t.ends_with("document.xml"))
        .filter(|t| zip.has(t))
        .unwrap_or_else(|| "word/document.xml".into());
    let body = zip
        .text(&main)
        .context("the Word document has no body; it may be locked with a password")?;
    // Style names are the same in every language; their ids are not.
    let mut styles: HashMap<String, usize> = HashMap::new();
    if let Some(x) = zip.text("word/styles.xml") {
        let mut id = String::new();
        for t in Xml::new(&x) {
            match t {
                Tok::Open("style", attrs, _) => id = attr(attrs, "styleId").unwrap_or_default(),
                Tok::Open("name", attrs, _) => {
                    let name = attr(attrs, "val").unwrap_or_default().to_lowercase();
                    let level = if name == "title" {
                        Some(1)
                    } else {
                        name.strip_prefix("heading ").and_then(|n| n.parse().ok())
                    };
                    if let Some(l) = level {
                        styles.insert(id.clone(), l);
                    }
                }
                _ => {}
            }
        }
    }
    let mut numbers = WordNumbers::load(zip);
    let mut parts = word_part(&body, &styles, &mut numbers);
    for (file, title) in [
        ("word/footnotes.xml", "Footnotes"),
        ("word/endnotes.xml", "Endnotes"),
        ("word/comments.xml", "Comments"),
    ] {
        if let Some(x) = zip.text(file) {
            let notes = word_part(&x, &styles, &mut numbers);
            if !notes.is_empty() {
                parts.push(format!("[{title}]\n{}", notes.join("\n")));
            }
        }
    }
    let mut edges: Vec<String> = Vec::new();
    for e in &zip.entries {
        if e.0.starts_with("word/header") || e.0.starts_with("word/footer") {
            let line = zip
                .text(&e.0)
                .map(|x| word_part(&x, &styles, &mut numbers).join(" "))
                .unwrap_or_default();
            if !line.is_empty() && !edges.contains(&line) {
                edges.push(line);
            }
        }
    }
    if !edges.is_empty() {
        parts.push(format!("[Header and footer]\n{}", edges.join("\n")));
    }
    Ok(parts.join("\n\n"))
}

// ── Excel ────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Plain,
    Date,
    Percent,
}

fn look_of(code: &str) -> Look {
    let mut plain = String::new();
    let (mut quoted, mut bracket) = (false, false);
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' => {
                chars.next();
            }
            '[' if !quoted => bracket = true,
            ']' if !quoted => bracket = false,
            c if !quoted && !bracket => plain.push(c.to_ascii_lowercase()),
            _ => {}
        }
    }
    let plain = plain
        .replace("general", "")
        .replace("am/pm", "")
        .replace("a/p", "");
    if plain.contains('%') {
        Look::Percent
    } else if plain.contains(['y', 'd', 'h'])
        || plain.contains("mm") && plain.contains('s')
        || plain.contains("mmm")
    {
        Look::Date
    } else {
        Look::Plain
    }
}

/// An Excel day number as a date, a time, or both.
fn excel_date(v: f64, since_1904: bool) -> Option<String> {
    if !(0.0..=2_958_466.0).contains(&v) {
        return None;
    }
    let day = v.trunc() as i64 + if since_1904 { 1462 } else { 0 };
    let secs = ((v - v.trunc()) * 86_400.0).round() as i64;
    let (day, secs) = (day + secs / 86_400, secs % 86_400);
    let time = format!(
        "{:02}:{:02}{}",
        secs / 3600,
        secs / 60 % 60,
        if secs % 60 == 0 {
            String::new()
        } else {
            format!(":{:02}", secs % 60)
        }
    );
    if day == 0 {
        return Some(time);
    }
    let date = chrono::NaiveDate::from_ymd_opt(1899, 12, 30)?
        .checked_add_signed(chrono::Duration::days(day))?;
    Some(if secs == 0 {
        date.format("%Y-%m-%d").to_string()
    } else {
        format!("{} {time}", date.format("%Y-%m-%d"))
    })
}

/// 0.30000000000000004 is 0.3.
fn tidy_number(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{:.10}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.len() > 1 && v.abs() >= 1e-9 {
        s.to_owned()
    } else {
        format!("{v}")
    }
}

fn column_of(reference: &str) -> Option<usize> {
    let letters: String = reference
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect();
    (!letters.is_empty() && letters.len() <= 3).then(|| {
        letters.bytes().fold(0usize, |n, b| {
            n * 26 + (b.to_ascii_uppercase() - b'A') as usize + 1
        }) - 1
    })
}

fn column_name(mut n: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'A' + (n % 26) as u8);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

fn xlsx(zip: &Zip) -> Result<String> {
    let book = zip
        .text("xl/workbook.xml")
        .context("the workbook cannot be read; it may be locked with a password")?;
    let relations = zip.relations("xl/workbook.xml");
    let mut shared: Vec<String> = Vec::new();
    if let Some(x) = zip.text("xl/sharedStrings.xml") {
        let (mut cur, mut in_t, mut phonetic) = (String::new(), false, false);
        for t in Xml::new(&x) {
            match t {
                Tok::Open("si", _, closed) => {
                    cur.clear();
                    if closed {
                        shared.push(String::new());
                    }
                }
                Tok::Close("si") => shared.push(std::mem::take(&mut cur)),
                Tok::Open("rPh", _, false) => phonetic = true,
                Tok::Close("rPh") => phonetic = false,
                Tok::Open("t", _, false) => in_t = true,
                Tok::Close("t") => in_t = false,
                Tok::Text(s) if in_t && !phonetic => cur.push_str(&s),
                _ => {}
            }
        }
    }
    let mut looks: Vec<Look> = Vec::new();
    if let Some(x) = zip.text("xl/styles.xml") {
        let mut custom: HashMap<usize, Look> = HashMap::new();
        let mut inside = false;
        for t in Xml::new(&x) {
            match t {
                Tok::Open("numFmt", a, _) => {
                    if let (Some(id), Some(code)) = (
                        attr(a, "numFmtId").and_then(|v| v.parse().ok()),
                        attr(a, "formatCode"),
                    ) {
                        custom.insert(id, look_of(&code));
                    }
                }
                Tok::Open("cellXfs", ..) => inside = true,
                Tok::Close("cellXfs") => inside = false,
                Tok::Open("xf", a, _) if inside => {
                    let id: usize = attr(a, "numFmtId")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    looks.push(custom.get(&id).copied().unwrap_or(match id {
                        9 | 10 => Look::Percent,
                        14..=22 | 27..=36 | 45..=47 | 50..=58 => Look::Date,
                        _ => Look::Plain,
                    }));
                }
                _ => {}
            }
        }
    }
    let mut since_1904 = false;
    let mut sheets: Vec<(String, String, bool)> = Vec::new();
    for t in Xml::new(&book) {
        match t {
            Tok::Open("workbookPr", a, _) => {
                since_1904 = attr(a, "date1904").is_some_and(|v| v == "1" || v == "true")
            }
            Tok::Open("sheet", a, _) => {
                let id = attr(a, "r:id")
                    .or_else(|| attr(a, "id"))
                    .unwrap_or_default();
                if let Some(part) = relations.get(&id) {
                    sheets.push((
                        attr(a, "name").unwrap_or_default(),
                        part.clone(),
                        attr(a, "state").is_some_and(|s| s != "visible"),
                    ));
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    for (name, part, hidden) in &sheets {
        let Some(x) = zip.text(part) else { continue };
        let mut rows: Vec<(usize, Vec<String>)> = Vec::new();
        let (mut row, mut cells): (usize, Vec<String>) = (0, Vec::new());
        let (mut col, mut kind, mut style) = (0usize, String::new(), 0usize);
        let (mut value, mut formula, mut target) = (String::new(), String::new(), 0u8);
        for t in Xml::new(&x) {
            match t {
                Tok::Open("row", a, _) => {
                    row = attr(a, "r").and_then(|v| v.parse().ok()).unwrap_or(row + 1);
                    cells.clear();
                    col = 0;
                }
                Tok::Open("c", a, closed) => {
                    col = attr(a, "r")
                        .and_then(|r| column_of(&r))
                        .unwrap_or(cells.len());
                    kind = attr(a, "t").unwrap_or_default();
                    style = attr(a, "s").and_then(|v| v.parse().ok()).unwrap_or(0);
                    value.clear();
                    formula.clear();
                    if closed {
                        target = 0;
                    }
                }
                Tok::Open("v" | "t", _, false) => target = 1,
                Tok::Open("f", _, false) => target = 2,
                Tok::Close("v" | "t" | "f") => target = 0,
                Tok::Text(s) if target == 1 => value.push_str(&s),
                Tok::Text(s) if target == 2 => formula.push_str(&s),
                Tok::Close("c") => {
                    let shown = match kind.as_str() {
                        "s" => value
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|n| shared.get(n).cloned())
                            .unwrap_or_default(),
                        "b" => {
                            if value.trim() == "1" {
                                "TRUE".into()
                            } else {
                                "FALSE".into()
                            }
                        }
                        "str" | "inlineStr" | "e" | "d" => value.clone(),
                        _ if value.is_empty() && !formula.is_empty() => format!("={formula}"),
                        _ => match value.trim().parse::<f64>() {
                            Ok(v) => match looks.get(style).copied().unwrap_or(Look::Plain) {
                                Look::Date => {
                                    excel_date(v, since_1904).unwrap_or_else(|| tidy_number(v))
                                }
                                Look::Percent => {
                                    format!("{}%", tidy_number((v * 1e10).round() / 1e8))
                                }
                                Look::Plain => tidy_number(v),
                            },
                            Err(_) => value.clone(),
                        },
                    };
                    if col < 2_000 && !shown.trim().is_empty() {
                        if cells.len() <= col {
                            cells.resize(col + 1, String::new());
                        }
                        cells[col] = shown.replace(['\r', '\n'], " ").trim().to_owned();
                    }
                }
                Tok::Close("row") if !cells.is_empty() => {
                    rows.push((row, std::mem::take(&mut cells)))
                }
                _ => {}
            }
        }
        let wide = rows.iter().map(|(_, c)| c.len()).max().unwrap_or(0);
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!(
            "## Sheet \"{name}\"{}: {} rows, {wide} columns\n",
            if *hidden { " (hidden)" } else { "" },
            rows.len()
        ));
        if wide > 0 {
            out.push_str(&format!(
                "row: {}\n",
                (0..wide.min(60))
                    .map(column_name)
                    .collect::<Vec<_>>()
                    .join(" | ")
            ));
        }
        for (n, c) in &rows {
            out.push_str(&format!("{n}: {}\n", c.join(" | ")));
        }
    }
    Ok(out.trim_end().to_owned())
}

// ── PowerPoint, OpenDocument, EPUB, RTF ──────────────────────────────────────

fn slide_lines(x: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut tables: Vec<(Vec<Vec<String>>, Vec<String>, String)> = Vec::new();
    let (mut para, mut in_t, mut field, mut level) = (String::new(), false, false, 0usize);
    for t in Xml::new(x) {
        match t {
            Tok::Open("t", _, false) => in_t = true,
            Tok::Close("t") => in_t = false,
            // The slide number is not content.
            Tok::Open("fld", a, false) => field = attr(a, "type").is_some_and(|t| t == "slidenum"),
            Tok::Close("fld") => field = false,
            Tok::Text(s) if in_t && !field => para.push_str(&s),
            Tok::Open("br", ..) => para.push('\n'),
            Tok::Open("pPr", a, _) => {
                level = attr(a, "lvl").and_then(|v| v.parse().ok()).unwrap_or(0)
            }
            Tok::Open("tbl", ..) => tables.push(Default::default()),
            Tok::Close("tc") => {
                if let Some(t) = tables.last_mut() {
                    let c = std::mem::take(&mut t.2).trim().to_owned();
                    t.1.push(c);
                }
            }
            Tok::Close("tr") => {
                if let Some(t) = tables.last_mut() {
                    let r = std::mem::take(&mut t.1);
                    t.0.push(r);
                }
            }
            Tok::Close("tbl") => {
                if let Some((rows, ..)) = tables.pop() {
                    out.push(table_text(&rows));
                }
            }
            Tok::Close("p") => {
                let text = std::mem::take(&mut para).trim().to_owned();
                if !text.is_empty() {
                    match tables.last_mut() {
                        Some(t) => t.2.push_str(&format!("{text}\n")),
                        None => out.push(format!("{}{text}", "  ".repeat(level))),
                    }
                }
                level = 0;
            }
            _ => {}
        }
    }
    out
}

fn pptx(zip: &Zip) -> Result<String> {
    let deck = zip
        .text("ppt/presentation.xml")
        .context("the presentation cannot be read; it may be locked with a password")?;
    let relations = zip.relations("ppt/presentation.xml");
    let mut order: Vec<String> = Vec::new();
    for t in Xml::new(&deck) {
        if let Tok::Open("sldId", a, _) = t {
            if let Some(p) = attr(a, "r:id").and_then(|id| relations.get(&id)) {
                order.push(p.clone());
            }
        }
    }
    if order.is_empty() {
        order = zip.numbered("ppt/slides/slide");
    }
    let mut out = Vec::new();
    for (n, part) in order.iter().enumerate() {
        let lines = zip.text(part).map(|x| slide_lines(&x)).unwrap_or_default();
        let mut s = format!(
            "## Slide {}\n{}",
            n + 1,
            if lines.is_empty() {
                "(no text; pictures only)".into()
            } else {
                lines.join("\n")
            }
        );
        if let Some(notes) = zip
            .relations(part)
            .into_values()
            .find(|p| p.contains("notesSlide"))
            .and_then(|p| zip.text(&p))
        {
            let notes = slide_lines(&notes).join("\n");
            if !notes.is_empty() {
                s.push_str(&format!("\n[Speaker notes] {notes}"));
            }
        }
        out.push(s);
    }
    Ok(out.join("\n\n"))
}

fn opendocument(zip: &Zip) -> Result<String> {
    let x = zip
        .text("content.xml")
        .context("the document has no content")?;
    let mut out: Vec<String> = Vec::new();
    let mut tables: Vec<(Vec<Vec<String>>, Vec<String>, String, usize)> = Vec::new();
    let (mut para, mut heading, mut depth, mut note, mut list) =
        (String::new(), 0usize, 0usize, 0usize, 0usize);
    for t in Xml::new(&x) {
        match t {
            Tok::Open("annotation", _, false) => note += 1,
            Tok::Close("annotation") => note = note.saturating_sub(1),
            _ if note > 0 => {}
            Tok::Open("p" | "h", a, closed) => {
                if !closed {
                    depth += 1;
                    heading = attr(a, "outline-level")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                }
            }
            Tok::Open("list", _, false) => list += 1,
            Tok::Close("list") => list = list.saturating_sub(1),
            Tok::Text(s) if depth > 0 => para.push_str(&s),
            Tok::Open("tab", ..) => para.push('\t'),
            Tok::Open("line-break", ..) => para.push('\n'),
            Tok::Open("s", a, _) if depth > 0 => para.push_str(
                &" ".repeat(
                    attr(a, "c")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1usize)
                        .min(50),
                ),
            ),
            Tok::Open("page", a, false) => {
                out.push(format!("## {}", attr(a, "name").unwrap_or_default()));
            }
            Tok::Open("table", a, false) => {
                if let Some(n) = attr(a, "name") {
                    out.push(format!("## {n}"));
                }
                tables.push(Default::default());
            }
            Tok::Open("table-cell" | "covered-table-cell", a, closed) => {
                let many = attr(a, "number-columns-repeated")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1usize);
                if let Some(t) = tables.last_mut() {
                    if closed {
                        t.1.extend(std::iter::repeat_n(String::new(), many.min(50)));
                    } else {
                        t.3 = many.min(50);
                    }
                }
            }
            Tok::Close("table-cell" | "covered-table-cell") => {
                if let Some(t) = tables.last_mut() {
                    let c = std::mem::take(&mut t.2).trim().to_owned();
                    t.1.extend(std::iter::repeat_n(c, t.3.max(1)));
                }
            }
            Tok::Close("table-row") => {
                if let Some(t) = tables.last_mut() {
                    let mut r = std::mem::take(&mut t.1);
                    while r.last().is_some_and(String::is_empty) {
                        r.pop();
                    }
                    if !r.is_empty() {
                        t.0.push(r);
                    }
                }
            }
            Tok::Close("table") => {
                if let Some((rows, ..)) = tables.pop() {
                    out.push(table_text(&rows));
                }
            }
            Tok::Close("p" | "h") => {
                depth = depth.saturating_sub(1);
                let text = std::mem::take(&mut para).trim().to_owned();
                if text.is_empty() {
                    continue;
                }
                match tables.last_mut() {
                    Some(t) => t.2.push_str(&format!("{text}\n")),
                    None if heading > 0 => {
                        out.push(format!("{} {text}", "#".repeat(heading.min(6))))
                    }
                    None if list > 0 => out.push(format!("{}- {text}", "  ".repeat(list - 1))),
                    None => out.push(text),
                }
                heading = 0;
            }
            _ => {}
        }
    }
    Ok(out.join("\n\n"))
}

fn epub(zip: &Zip) -> Result<String> {
    let mut package = String::new();
    if let Some(x) = zip.text("META-INF/container.xml") {
        for t in Xml::new(&x) {
            if let Tok::Open("rootfile", a, _) = t {
                package = attr(a, "full-path").unwrap_or_default();
            }
        }
    }
    let x = zip
        .text(&package)
        .context("the book's contents list is missing")?;
    let dir = package
        .rsplit_once('/')
        .map(|(d, _)| format!("{d}/"))
        .unwrap_or_default();
    let mut files: HashMap<String, String> = HashMap::new();
    let mut out = Vec::new();
    for t in Xml::new(&x) {
        let Tok::Open(name, a, _) = t else { continue };
        match name {
            "item" => {
                if let (Some(id), Some(href)) = (attr(a, "id"), attr(a, "href")) {
                    let href = urlencoding::decode(&href)
                        .map(|h| h.into_owned())
                        .unwrap_or(href.clone());
                    files.insert(id, format!("{dir}{href}"));
                }
            }
            "itemref" => {
                if let Some(h) = attr(a, "idref")
                    .and_then(|id| files.get(&id).cloned())
                    .and_then(|f| zip.text(&f))
                {
                    let text = html_to_text(&h);
                    if !text.is_empty() {
                        out.push(text);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out.join("\n\n"))
}

fn rtf(raw: &[u8]) -> String {
    let s: Vec<char> = raw.iter().map(|b| char::from(*b)).collect();
    let (mut out, mut i) = (String::new(), 0usize);
    let mut hidden: Vec<bool> = vec![false];
    let mut skip_after_unicode = 0usize;
    let mut high: Option<u16> = None;
    while i < s.len() {
        let hide = hidden.last().copied().unwrap_or(false);
        match s[i] {
            '{' => {
                hidden.push(hide);
                i += 1;
            }
            '}' => {
                if hidden.len() > 1 {
                    hidden.pop();
                }
                i += 1;
            }
            '\\' => {
                i += 1;
                let Some(c) = s.get(i).copied() else { break };
                if c == '\'' {
                    let code: String = s.iter().skip(i + 1).take(2).collect();
                    i += 3;
                    if skip_after_unicode > 0 {
                        skip_after_unicode -= 1;
                    } else if let Some(b) = u8::from_str_radix(&code, 16).ok().filter(|_| !hide) {
                        let win: Vec<char> = "€•‚ƒ„…†‡ˆ‰Š‹Œ•Ž••‘’“”•–—˜™š›œ•žŸ".chars().collect();
                        out.push(if (0x80..0xA0).contains(&b) {
                            win[(b - 0x80) as usize]
                        } else {
                            char::from(b)
                        });
                    }
                    continue;
                }
                if !c.is_ascii_alphabetic() {
                    match c {
                        '*' => {
                            if let Some(h) = hidden.last_mut() {
                                *h = true;
                            }
                        }
                        '\\' | '{' | '}' if !hide => out.push(c),
                        '~' if !hide => out.push(' '),
                        '_' if !hide => out.push('-'),
                        _ => {}
                    }
                    i += 1;
                    continue;
                }
                let mut word = String::new();
                while i < s.len() && s[i].is_ascii_alphabetic() {
                    word.push(s[i]);
                    i += 1;
                }
                let mut num = String::new();
                while i < s.len() && (s[i].is_ascii_digit() || num.is_empty() && s[i] == '-') {
                    num.push(s[i]);
                    i += 1;
                }
                if s.get(i) == Some(&' ') {
                    i += 1;
                }
                match word.as_str() {
                    "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "object"
                    | "themedata" | "datastore" | "listtable" | "listoverridetable"
                    | "generator" => {
                        if let Some(h) = hidden.last_mut() {
                            *h = true;
                        }
                    }
                    _ if hide => {}
                    "par" | "line" | "row" | "sect" | "page" => out.push('\n'),
                    "tab" => out.push('\t'),
                    "cell" => out.push_str(" | "),
                    "emdash" => out.push('—'),
                    "endash" => out.push('–'),
                    "bullet" => out.push('•'),
                    "lquote" => out.push('‘'),
                    "rquote" => out.push('’'),
                    "ldblquote" => out.push('“'),
                    "rdblquote" => out.push('”'),
                    "u" => {
                        let unit = num.parse::<i32>().unwrap_or(0).rem_euclid(65_536) as u16;
                        match (high.take(), unit) {
                            (_, 0xD800..=0xDBFF) => high = Some(unit),
                            (Some(h), _) => out.push_str(&String::from_utf16_lossy(&[h, unit])),
                            (None, _) => out.push_str(&String::from_utf16_lossy(&[unit])),
                        }
                        // One plain character follows for programs that know no Unicode.
                        skip_after_unicode = 1;
                    }
                    _ => {}
                }
            }
            '\r' | '\n' => i += 1,
            c => {
                if skip_after_unicode > 0 {
                    skip_after_unicode -= 1;
                } else if !hide {
                    out.push(c);
                }
                i += 1;
            }
        }
    }
    out.lines()
        .map(|l| l.trim().trim_end_matches('|').trim_end())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

// ── Reading ──────────────────────────────────────────────────────────────────

/// What a file that is not plain text says, or None when it is plain text (or nothing Ghost knows).
/// Blocking; call off the async threads.
pub fn read(path: &Path) -> Result<Option<String>> {
    read_with(path, true)
}

/// The same without reading words out of pictures, for looking through many files.
pub fn read_quick(path: &Path) -> Result<Option<String>> {
    read_with(path, false)
}

/// The text of a PDF that came as bytes (from the web), scanned pages read from their
/// pictures. Blocking; call off the async threads.
pub fn pdf_text(data: &[u8]) -> Result<String> {
    let text = pdf(data, true)?;
    Ok(if text.trim().is_empty() {
        "(the document opens, but holds no text)".into()
    } else {
        text
    })
}

/// Is this a kind of file whose text has to be taken out of it?
pub fn is_document(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "pdf" | "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "epub" | "rtf"
    )
}

fn read_with(path: &Path, eyes: bool) -> Result<Option<String>> {
    let size = std::fs::metadata(path)
        .with_context(|| format!("cannot open {}", path.display()))?
        .len();
    let mut head = [0u8; 8];
    let got = std::fs::File::open(path)?.read(&mut head)?;
    let head = &head[..got];
    let ext = extension(path);
    let known = head.starts_with(b"%PDF")
        || head.starts_with(b"PK\x03\x04")
        || head.starts_with(b"{\\rtf")
        || head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0])
        || is_picture(path)
        || ext == "pdf";
    if !known {
        if matches!(
            ext.as_str(),
            "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "epub"
        ) {
            bail!("{} is not a real .{ext} file: its contents are not an office document, so no office program will open it", path.display());
        }
        return Ok(None);
    }
    if size > MAX_FILE {
        bail!(
            "{} is {} MB; too large to read",
            path.display(),
            size / 1_048_576
        );
    }
    let data = std::fs::read(path)?;
    let text = if head.starts_with(b"PK\x03\x04") {
        let zip = Zip::open(data)?;
        if zip.has("word/document.xml") || ext == "docx" {
            docx(&zip)?
        } else if zip.has("xl/workbook.xml") {
            xlsx(&zip)?
        } else if zip.has("ppt/presentation.xml") {
            pptx(&zip)?
        } else if zip.has("META-INF/container.xml")
            && zip.text("mimetype").is_some_and(|m| m.contains("epub"))
        {
            epub(&zip)?
        } else if zip.has("content.xml") && zip.has("META-INF/manifest.xml") {
            opendocument(&zip)?
        } else {
            let mut list: Vec<&str> = zip.entries.iter().map(|e| e.0.as_str()).collect();
            let total = list.len();
            list.truncate(300);
            format!(
                "An archive with {total} entries:\n{}{}",
                list.join("\n"),
                if total > 300 { "\n…" } else { "" }
            )
        }
    } else if head.starts_with(b"{\\rtf") {
        rtf(&data)
    } else if head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        bail!("{} is in the old office format (.doc/.xls/.ppt) or locked with a password. Open it in its program and save it as .docx, .xlsx or .pptx", path.display());
    } else if is_picture(path) && !eyes {
        "(a picture)".into()
    } else if is_picture(path) {
        let said = super::ocr::read_image(&data)?;
        if said.is_empty() {
            "(a picture without readable text; look at it with the screen tools if what it shows matters)".into()
        } else {
            format!(
                "(text Windows read in this picture; letters may be wrong)\n{}",
                said.join("\n")
            )
        }
    } else {
        pdf(&data, eyes)?
    };
    Ok(Some(if text.trim().is_empty() {
        "(the document opens, but holds no text)".into()
    } else {
        text
    }))
}

fn pdf(data: &[u8], eyes: bool) -> Result<String> {
    let mut p = super::pdftext::read(data)?;
    let mut read_by_eye = 0;
    let scans = std::mem::take(&mut p.scans);
    for (page, jpeg) in scans.into_iter().filter(|_| eyes) {
        if let Ok(lines) = super::ocr::read_image(&jpeg) {
            if !lines.is_empty() {
                p.pages[page] = lines.join("\n");
                read_by_eye += 1;
            }
        }
    }
    let n = p.pages.len();
    let mut out = String::new();
    if read_by_eye > 0 {
        out.push_str(&format!("({read_by_eye} scanned page(s) were read from their pictures; letters may be wrong.)\n"));
    }
    if p.scanned > read_by_eye {
        out.push_str(&format!(
            "({} page(s) are pictures without text that could not be read.)\n",
            p.scanned - read_by_eye
        ));
    }
    if p.garbled {
        out.push_str("(Part of the text cannot be decoded: the file does not say which letters its signs stand for.)\n");
    }
    for (k, page) in p.pages.iter().enumerate() {
        out.push_str(&format!("\n--- page {} of {n} ---\n{page}\n", k + 1));
    }
    if p.cut {
        out.push_str("\n(The file is very large; reading stopped here.)\n");
    }
    Ok(out.trim().to_owned())
}

// ── Markdown ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq)]
struct Run {
    text: String,
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
    link: Option<String>,
}

fn inline(s: &str) -> Vec<Run> {
    let c: Vec<char> = s.chars().collect();
    let mut out: Vec<Run> = Vec::new();
    let mut cur = Run::default();
    let mut i = 0;
    let flush = |cur: &mut Run, out: &mut Vec<Run>| {
        if !cur.text.is_empty() {
            out.push(cur.clone());
            cur.text.clear();
        }
    };
    let find = |from: usize, mark: &str| -> Option<usize> {
        let m: Vec<char> = mark.chars().collect();
        (from..c.len().saturating_sub(m.len() - 1)).find(|k| c[*k..*k + m.len()] == m[..])
    };
    while i < c.len() {
        let two: String = c[i..(i + 2).min(c.len())].iter().collect();
        let after = c.get(i + 1).copied();
        match c[i] {
            '\\' if after.is_some_and(|a| a.is_ascii_punctuation()) => {
                cur.text.push(c[i + 1]);
                i += 2;
            }
            '`' => match find(i + 1, "`") {
                Some(e) => {
                    flush(&mut cur, &mut out);
                    out.push(Run {
                        text: c[i + 1..e].iter().collect(),
                        code: true,
                        ..Run {
                            text: String::new(),
                            ..cur.clone()
                        }
                    });
                    i = e + 1;
                }
                None => {
                    cur.text.push('`');
                    i += 1;
                }
            },
            '*' | '_' | '~' if matches!(two.as_str(), "**" | "__" | "~~") => {
                let on = if c[i] == '~' { cur.strike } else { cur.bold };
                if on || find(i + 2, &two).is_some() {
                    flush(&mut cur, &mut out);
                    if c[i] == '~' {
                        cur.strike = !on;
                    } else {
                        cur.bold = !on;
                    }
                } else {
                    cur.text.push_str(&two);
                }
                i += 2;
            }
            m @ ('*' | '_') => {
                let before = i.checked_sub(1).map(|k| c[k]);
                // snake_case and 2 * 3 are not emphasis.
                let opens = !cur.italic
                    && after.is_some_and(|a| !a.is_whitespace())
                    && before.is_none_or(|b| !b.is_alphanumeric())
                    && find(i + 1, &m.to_string()).is_some();
                let closes = cur.italic
                    && before.is_some_and(|b| !b.is_whitespace())
                    && after.is_none_or(|a| !a.is_alphanumeric());
                if opens || closes {
                    flush(&mut cur, &mut out);
                    cur.italic = opens;
                } else {
                    cur.text.push(m);
                }
                i += 1;
            }
            '[' | '!' if c[i] == '[' || after == Some('[') => {
                let start = if c[i] == '!' { i + 2 } else { i + 1 };
                let done = find(start, "](").and_then(|m| find(m + 2, ")").map(|e| (m, e)));
                match done {
                    Some((m, e)) => {
                        flush(&mut cur, &mut out);
                        let url: String = c[m + 2..e]
                            .iter()
                            .collect::<String>()
                            .split_whitespace()
                            .next()
                            .unwrap_or("")
                            .to_owned();
                        let text: String = c[start..m].iter().collect();
                        out.push(Run {
                            text: if text.is_empty() { url.clone() } else { text },
                            link: Some(url),
                            ..Run {
                                text: String::new(),
                                ..cur.clone()
                            }
                        });
                        i = e + 1;
                    }
                    None => {
                        cur.text.push(c[i]);
                        i += 1;
                    }
                }
            }
            ch => {
                cur.text.push(ch);
                i += 1;
            }
        }
    }
    flush(&mut cur, &mut out);
    out
}

#[derive(Debug, Clone, PartialEq)]
enum Block {
    Heading(usize, String),
    Para(String),
    /// level, its number (0 = a bullet), text
    Item(usize, usize, String),
    Quote(String),
    Code(String),
    Table(Vec<Vec<String>>),
    Rule,
    PageBreak,
}

fn cells_of(line: &str) -> Vec<String> {
    let l = line.trim();
    let l = l.strip_prefix('|').unwrap_or(l);
    let l = l
        .strip_suffix('|')
        .filter(|r| !r.ends_with('\\'))
        .unwrap_or(l);
    let mut out = vec![String::new()];
    let mut chars = l.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                if let Some(x) = out.last_mut() {
                    x.push('|');
                }
            }
            '|' => out.push(String::new()),
            c => {
                if let Some(x) = out.last_mut() {
                    x.push(c);
                }
            }
        }
    }
    out.into_iter().map(|s| s.trim().to_owned()).collect()
}

fn is_divider(line: &str) -> bool {
    let cells = cells_of(line);
    line.contains('-')
        && cells.iter().all(|c| {
            !c.is_empty() && c.chars().all(|x| matches!(x, '-' | ':' | ' ')) && c.contains('-')
        })
}

fn blocks(md: &str) -> Vec<Block> {
    let lines: Vec<&str> = md.lines().collect();
    let mut out: Vec<Block> = Vec::new();
    let mut open = false; // the last paragraph goes on
    let mut i = 0;
    while i < lines.len() {
        let raw = lines[i];
        let l = raw.trim();
        i += 1;
        let number = {
            let digits = l.chars().take_while(char::is_ascii_digit).count();
            (1..=3)
                .contains(&digits)
                .then(|| {
                    l[digits..]
                        .strip_prefix(". ")
                        .or_else(|| l[digits..].strip_prefix(") "))
                })
                .flatten()
                .map(|t| (l[..digits].parse().unwrap_or(1).max(1), t))
        };
        let bullet = ["- ", "* ", "+ ", "• "]
            .iter()
            .find_map(|m| l.strip_prefix(m));
        let hashes = l.chars().take_while(|c| *c == '#').count();
        if l.starts_with("```") || l.starts_with("~~~") {
            let fence = &l[..3];
            let mut code = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with(fence) {
                code.push(lines[i]);
                i += 1;
            }
            i += 1;
            out.push(Block::Code(code.join("\n")));
            open = false;
        } else if l.is_empty() {
            open = false;
        } else if (1..=6).contains(&hashes) && l[hashes..].starts_with(' ') {
            out.push(Block::Heading(
                hashes,
                l[hashes..].trim().trim_end_matches('#').trim().to_owned(),
            ));
            open = false;
        } else if l.starts_with('|')
            || (l.contains('|')
                && lines
                    .get(i)
                    .is_some_and(|n| is_divider(n) && n.contains('|')))
        {
            let mut rows = vec![cells_of(l)];
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                if !is_divider(lines[i]) {
                    rows.push(cells_of(lines[i]));
                }
                i += 1;
            }
            rows.retain(|r| !r.iter().all(String::is_empty));
            out.push(Block::Table(rows));
            open = false;
        } else if l.eq_ignore_ascii_case("\\pagebreak")
            || l.eq_ignore_ascii_case("<!-- pagebreak -->")
        {
            out.push(Block::PageBreak);
            open = false;
        } else if l.len() >= 3
            && ['-', '*', '_']
                .iter()
                .any(|m| l.chars().all(|c| c == *m || c == ' ') && l.matches(*m).count() >= 3)
        {
            out.push(Block::Rule);
            open = false;
        } else if let Some(q) = l.strip_prefix('>') {
            match out.last_mut() {
                Some(Block::Quote(t)) if open => t.push_str(&format!("\n{}", q.trim())),
                _ => out.push(Block::Quote(q.trim().to_owned())),
            }
            open = true;
        } else if let Some((n, text)) = bullet.map(|t| (0usize, t)).or(number) {
            let indent: usize = raw
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(|c| if c == '\t' { 4 } else { 1 })
                .sum();
            let text = text
                .trim()
                .strip_prefix("[ ] ")
                .map(|t| format!("☐ {t}"))
                .or_else(|| text.trim().strip_prefix("[x] ").map(|t| format!("☑ {t}")))
                .unwrap_or_else(|| text.trim().to_owned());
            out.push(Block::Item((indent / 2).min(4), n, text));
            open = true;
        } else {
            match out.last_mut() {
                Some(Block::Para(t) | Block::Item(_, _, t)) if open => {
                    t.push_str(&format!("\n{l}"))
                }
                _ => out.push(Block::Para(l.to_owned())),
            }
            open = true;
        }
    }
    out
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if (c as u32) < 32 && !matches!(c, '\t' | '\n') => {}
            '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

// ── Writing Word ─────────────────────────────────────────────────────────────

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006";

fn word_runs(text: &str, links: &mut Vec<String>) -> String {
    let mut out = String::new();
    for r in inline(text) {
        let mut pr = String::new();
        if r.code {
            pr.push_str("<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/>");
        }
        if r.bold {
            pr.push_str("<w:b/><w:bCs/>");
        }
        if r.italic {
            pr.push_str("<w:i/><w:iCs/>");
        }
        if r.strike {
            pr.push_str("<w:strike/>");
        }
        let link = r
            .link
            .as_ref()
            .filter(|u| u.contains("://") || u.starts_with("mailto:"));
        if link.is_some() {
            pr.push_str("<w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/>");
        }
        let mut run = String::new();
        for (k, line) in r.text.split('\n').enumerate() {
            if k > 0 {
                run.push_str("<w:br/>");
            }
            run.push_str(&format!(
                "<w:t xml:space=\"preserve\">{}</w:t>",
                esc(line).replace('\t', "    ")
            ));
        }
        let run = format!("<w:r><w:rPr>{pr}</w:rPr>{run}</w:r>");
        match link {
            Some(u) => {
                links.push(u.clone());
                out.push_str(&format!(
                    "<w:hyperlink r:id=\"rIdL{}\">{run}</w:hyperlink>",
                    links.len()
                ));
            }
            None => out.push_str(&run),
        }
    }
    out
}

pub fn docx_from(markdown: &str) -> Vec<u8> {
    let mut body = String::new();
    let mut links: Vec<String> = Vec::new();
    // A list that starts at 1 is a new list; each level has its own. (What every list starts at.)
    let mut lists: Vec<usize> = Vec::new();
    let mut current = [0usize; 5];
    let para = |style: &str, extra: &str, runs: &str| {
        format!("<w:p><w:pPr><w:pStyle w:val=\"{style}\"/>{extra}</w:pPr>{runs}</w:p>")
    };
    for b in blocks(markdown) {
        match b {
            Block::Heading(l, t) => body.push_str(&para(&format!("Heading{l}"), "", &word_runs(&t, &mut links))),
            Block::Para(t) => body.push_str(&para("Normal", "", &word_runs(&t, &mut links))),
            Block::Quote(t) => body.push_str(&para("Quote", "", &word_runs(&t, &mut links))),
            Block::Item(l, n, t) => {
                if n == 1 || n > 1 && current[l] == 0 {
                    lists.push(n);
                    current[l] = lists.len() + 1;
                }
                let id = if n > 0 { current[l] } else { 1 };
                body.push_str(&para("ListParagraph", &format!("<w:numPr><w:ilvl w:val=\"{l}\"/><w:numId w:val=\"{id}\"/></w:numPr>"), &word_runs(&t, &mut links)));
            }
            Block::Code(t) => {
                let lines: Vec<String> = t.lines().map(|l| format!("<w:t xml:space=\"preserve\">{}</w:t>", esc(l).replace('\t', "    "))).collect();
                body.push_str(&para("Code", "", &format!("<w:r>{}</w:r>", lines.join("<w:br/>"))));
            }
            Block::Rule => body.push_str("<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"A6A6A6\"/></w:pBdr></w:pPr></w:p>"),
            Block::PageBreak => body.push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>"),
            Block::Table(rows) => {
                let wide = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
                let each = 9_000 / wide;
                body.push_str("<w:tbl><w:tblPr><w:tblStyle w:val=\"TableGrid\"/><w:tblW w:w=\"5000\" w:type=\"pct\"/></w:tblPr><w:tblGrid>");
                body.push_str(&format!("<w:gridCol w:w=\"{each}\"/>").repeat(wide));
                body.push_str("</w:tblGrid>");
                for (n, row) in rows.iter().enumerate() {
                    body.push_str(if n == 0 { "<w:tr><w:trPr><w:tblHeader/></w:trPr>" } else { "<w:tr>" });
                    for k in 0..wide {
                        let text = row.get(k).map_or("", String::as_str);
                        let text = if n == 0 && !text.is_empty() && !text.contains("**") { format!("**{text}**") } else { text.to_owned() };
                        let shade = if n == 0 { "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F2F2F2\"/>" } else { "" };
                        body.push_str(&format!(
                            "<w:tc><w:tcPr><w:tcW w:w=\"{each}\" w:type=\"dxa\"/>{shade}</w:tcPr><w:p>{}</w:p></w:tc>",
                            word_runs(&text.replace("<br>", "\n").replace("<br/>", "\n"), &mut links)
                        ));
                    }
                    body.push_str("</w:tr>");
                }
                body.push_str("</w:tbl><w:p/>");
            }
        }
    }
    let mut styles = String::from("<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"Calibri\" w:cs=\"Nirmala UI\"/><w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"140\" w:line=\"264\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style>");
    for (n, size) in [36, 30, 26, 24, 22, 22].iter().enumerate() {
        let l = n + 1;
        styles.push_str(&format!("<w:style w:type=\"paragraph\" w:styleId=\"Heading{l}\"><w:name w:val=\"heading {l}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:pPr><w:keepNext/><w:spacing w:before=\"280\" w:after=\"100\"/><w:outlineLvl w:val=\"{n}\"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/></w:rPr></w:style>"));
    }
    styles.push_str("<w:style w:type=\"paragraph\" w:styleId=\"ListParagraph\"><w:name w:val=\"List Paragraph\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:spacing w:after=\"60\"/></w:pPr></w:style><w:style w:type=\"paragraph\" w:styleId=\"Quote\"><w:name w:val=\"Quote\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:ind w:left=\"567\"/></w:pPr><w:rPr><w:i/><w:iCs/><w:color w:val=\"595959\"/></w:rPr></w:style><w:style w:type=\"paragraph\" w:styleId=\"Code\"><w:name w:val=\"Code\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F5F5F5\"/><w:spacing w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/><w:sz w:val=\"20\"/></w:rPr></w:style><w:style w:type=\"table\" w:styleId=\"TableGrid\"><w:name w:val=\"Table Grid\"/><w:tblPr><w:tblBorders>");
    for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
        styles.push_str(&format!(
            "<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"BFBFBF\"/>"
        ));
    }
    styles.push_str("</w:tblBorders><w:tblCellMar><w:left w:w=\"100\" w:type=\"dxa\"/><w:right w:w=\"100\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>");
    let levels = |bullet: bool| -> String {
        (0..5)
            .map(|l| {
                let (fmt, text) = if bullet { ("bullet", ["•", "–", "•", "–", "•"][l].to_owned()) } else { (["decimal", "lowerLetter", "lowerRoman", "decimal", "lowerLetter"][l], format!("%{}.", l + 1)) };
                format!("<w:lvl w:ilvl=\"{l}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{fmt}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>", 720 + 360 * l)
            })
            .collect()
    };
    let mut numbering = format!(
        "<w:abstractNum w:abstractNumId=\"0\"><w:multiLevelType w:val=\"hybridMultilevel\"/>{}</w:abstractNum><w:abstractNum w:abstractNumId=\"1\"><w:multiLevelType w:val=\"hybridMultilevel\"/>{}</w:abstractNum><w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>",
        levels(true),
        levels(false)
    );
    for (n, start) in lists.iter().enumerate() {
        let starts: String = (0..5).map(|l| format!("<w:lvlOverride w:ilvl=\"{l}\"><w:startOverride w:val=\"{start}\"/></w:lvlOverride>")).collect();
        numbering.push_str(&format!(
            "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"1\"/>{starts}</w:num>",
            n + 2
        ));
    }
    let mut rels = format!("<Relationship Id=\"rId1\" Type=\"{REL}/styles\" Target=\"styles.xml\"/><Relationship Id=\"rId2\" Type=\"{REL}/numbering\" Target=\"numbering.xml\"/>");
    for (n, u) in links.iter().enumerate() {
        rels.push_str(&format!("<Relationship Id=\"rIdL{}\" Type=\"{REL}/hyperlink\" Target=\"{}\" TargetMode=\"External\"/>", n + 1, esc(u)));
    }
    zip_of(&[
        ("[Content_Types].xml", format!("{XML}<Types xmlns=\"{PKG}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/><Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/></Types>")),
        ("_rels/.rels", format!("{XML}<Relationships xmlns=\"{PKG}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"word/document.xml\"/></Relationships>")),
        ("word/document.xml", format!("{XML}<w:document {W}><w:body>{body}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1300\" w:bottom=\"1440\" w:left=\"1300\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>")),
        ("word/styles.xml", format!("{XML}<w:styles {W}>{styles}</w:styles>")),
        ("word/numbering.xml", format!("{XML}<w:numbering {W}>{numbering}</w:numbering>")),
        ("word/_rels/document.xml.rels", format!("{XML}<Relationships xmlns=\"{PKG}/relationships\">{rels}</Relationships>")),
    ])
}

// ── Writing Excel ────────────────────────────────────────────────────────────

fn split_csv(text: &str) -> Vec<Vec<String>> {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let sep = if first.contains('\t') {
        '\t'
    } else if first.matches(';').count() > first.matches(',').count() {
        ';'
    } else {
        ','
    };
    let mut rows = Vec::new();
    let (mut row, mut cell, mut quoted, mut was_quoted) = (Vec::new(), String::new(), false, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' if quoted => quoted = false,
            '"' if cell.trim().is_empty() && !was_quoted => {
                cell.clear();
                quoted = true;
                was_quoted = true;
            }
            c if c == sep && !quoted => {
                row.push(std::mem::take(&mut cell));
                was_quoted = false;
            }
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                was_quoted = false;
                rows.push(std::mem::take(&mut row));
            }
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows.iter_mut()
        .flatten()
        .for_each(|c| *c = c.trim().to_owned());
    rows.retain(|r| !r.iter().all(String::is_empty));
    rows
}

fn json_rows(v: &serde_json::Value) -> Option<Vec<Vec<String>>> {
    let cell = |v: &serde_json::Value| match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    let list = v.as_array()?;
    if list.first()?.is_array() {
        return Some(
            list.iter()
                .map(|r| {
                    r.as_array()
                        .map(|r| r.iter().map(cell).collect())
                        .unwrap_or_default()
                })
                .collect(),
        );
    }
    let mut heads: Vec<String> = Vec::new();
    for o in list {
        for k in o.as_object()?.keys() {
            if !heads.contains(k) {
                heads.push(k.clone());
            }
        }
    }
    let mut rows = vec![heads.clone()];
    rows.extend(list.iter().map(|o| {
        heads
            .iter()
            .map(|h| cell(&o[h.as_str()]))
            .collect::<Vec<_>>()
    }));
    Some(rows)
}

/// The tables in a text: JSON rows, Markdown tables (a heading above names the sheet) or CSV.
fn sheets_of(text: &str) -> Vec<(String, Vec<Vec<String>>)> {
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.starts_with(['[', '{']) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
            if let Some(rows) = json_rows(&v) {
                return vec![("Sheet1".into(), rows)];
            }
            let named: Vec<_> = v
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| Some((k.clone(), json_rows(v)?)))
                .collect();
            if !named.is_empty() {
                return named;
            }
        }
    }
    let mut out: Vec<(String, Vec<Vec<String>>)> = Vec::new();
    if text.lines().any(|l| l.trim().starts_with('|')) {
        let mut name = String::new();
        for b in blocks(text) {
            match b {
                Block::Heading(_, t) => name = t,
                Block::Table(rows) => out.push((std::mem::take(&mut name), rows)),
                _ => {}
            }
        }
    } else {
        // "## Name" lines part the sheets.
        let (mut name, mut part) = (String::new(), String::new());
        let mut push = |name: &mut String, part: &mut String| {
            let rows = split_csv(part);
            if !rows.is_empty() {
                out.push((std::mem::take(name), rows));
            }
            part.clear();
        };
        for l in text.lines() {
            match l
                .strip_prefix('#')
                .filter(|_| l.trim_start_matches('#').starts_with(' '))
            {
                Some(_) => {
                    push(&mut name, &mut part);
                    name = l.trim_start_matches('#').trim().to_owned();
                }
                None => {
                    part.push_str(l);
                    part.push('\n');
                }
            }
        }
        push(&mut name, &mut part);
    }
    out
}

/// How a cell is stored: (attributes, inner XML).
fn excel_cell(text: &str, head: bool) -> (String, String) {
    let words = |style: usize| {
        (
            format!(
                " t=\"inlineStr\"{}",
                if style > 0 {
                    format!(" s=\"{style}\"")
                } else {
                    String::new()
                }
            ),
            format!("<is><t xml:space=\"preserve\">{}</t></is>", esc(text)),
        )
    };
    if head {
        return words(1);
    }
    if let Some(f) = text
        .strip_prefix('=')
        .filter(|f| !f.is_empty() && !f.starts_with(['=', ' ', '>']))
    {
        return (String::new(), format!("<f>{}</f>", esc(f)));
    }
    if matches!(text, "TRUE" | "FALSE") {
        return (
            " t=\"b\"".into(),
            format!("<v>{}</v>", u8::from(text == "TRUE")),
        );
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        if text.len() == 10 {
            if let Some(zero) = chrono::NaiveDate::from_ymd_opt(1899, 12, 30) {
                return (
                    " s=\"2\"".into(),
                    format!("<v>{}</v>", (d - zero).num_days()),
                );
            }
        }
    }
    let (body, style) = if let Some(p) = text.strip_suffix('%') {
        (p.trim(), 3)
    } else if let Some((k, r)) = [("₹", 5), ("Rs.", 5), ("$", 6), ("€", 7), ("£", 8)]
        .iter()
        .find_map(|(s, k)| text.strip_prefix(s).map(|r| (*k, r)))
    {
        (r.trim(), k)
    } else if text.contains(',') {
        (text, if text.contains('.') { 4 } else { 9 })
    } else {
        (text, 0)
    };
    let digits = body.strip_prefix('-').unwrap_or(body);
    // Codes, phone numbers and card numbers are words: 007, +91…, 16 digits.
    let grouped = digits.contains(',');
    let plain = digits.replace(',', "");
    let proper = !plain.is_empty()
        && plain.chars().all(|c| c.is_ascii_digit() || c == '.')
        && plain.matches('.').count() <= 1
        && plain.starts_with(|c: char| c.is_ascii_digit())
        && !plain.ends_with('.')
        && !(plain.len() > 1 && plain.starts_with('0') && !plain.starts_with("0."))
        && plain.chars().filter(char::is_ascii_digit).count() <= 15
        && (!grouped
            || digits
                .split('.')
                .next()
                .unwrap_or("")
                .split(',')
                .enumerate()
                .all(|(k, g)| {
                    if k == 0 {
                        (1..=3).contains(&g.len())
                    } else {
                        (2..=3).contains(&g.len())
                    }
                })
                && digits
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .rsplit(',')
                    .next()
                    .is_some_and(|g| g.len() == 3));
    if !proper {
        return words(0);
    }
    let v: f64 = plain.parse().unwrap_or(0.0);
    let v = if style == 3 { v / 100.0 } else { v };
    let shown = if style == 3 {
        format!("{}", (v * 1e12).round() / 1e12)
    } else {
        plain.clone()
    };
    (
        if style > 0 {
            format!(" s=\"{style}\"")
        } else {
            String::new()
        },
        format!(
            "<v>{}{shown}</v>",
            if body.starts_with('-') { "-" } else { "" }
        ),
    )
}

pub fn xlsx_from(text: &str) -> Result<Vec<u8>> {
    const S: &str = "xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
    let sheets = sheets_of(text);
    if sheets.is_empty() {
        bail!("no table found. Give the rows as CSV (first row = column names), as a Markdown table, or as JSON rows; a line `## Name` starts another sheet");
    }
    let mut names: Vec<String> = Vec::new();
    let mut parts: Vec<(String, String)> = Vec::new();
    for (n, (name, rows)) in sheets.iter().enumerate() {
        let mut clean: String = name
            .chars()
            .filter(|c| !matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']' | '\''))
            .take(28)
            .collect::<String>()
            .trim()
            .to_owned();
        if clean.is_empty() || names.iter().any(|x| x.eq_ignore_ascii_case(&clean)) {
            clean = format!(
                "{}{}",
                if clean.is_empty() {
                    "Sheet".to_owned()
                } else {
                    clean
                },
                n + 1
            );
        }
        names.push(clean);
        let wide = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let mut data = String::new();
        for (r, row) in rows.iter().enumerate() {
            data.push_str(&format!("<row r=\"{}\">", r + 1));
            for (c, cell) in row.iter().enumerate().filter(|(_, c)| !c.is_empty()) {
                let (a, inner) = excel_cell(cell.trim_matches('*'), r == 0 && rows.len() > 1);
                data.push_str(&format!(
                    "<c r=\"{}{}\"{a}>{inner}</c>",
                    column_name(c),
                    r + 1
                ));
            }
            data.push_str("</row>");
        }
        let widths: String = (0..wide)
            .map(|c| {
                let w = rows
                    .iter()
                    .filter_map(|r| r.get(c))
                    .map(|t| t.chars().count())
                    .max()
                    .unwrap_or(8)
                    .clamp(8, 60)
                    + 2;
                format!(
                    "<col min=\"{0}\" max=\"{0}\" width=\"{w}\" customWidth=\"1\"/>",
                    c + 1
                )
            })
            .collect();
        let freeze = if rows.len() > 1 {
            "<sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/></sheetView></sheetViews>"
        } else {
            ""
        };
        parts.push((format!("xl/worksheets/sheet{}.xml", n + 1), format!("{XML}<worksheet {S}>{freeze}<cols>{widths}</cols><sheetData>{data}</sheetData></worksheet>")));
    }
    let list: String = names
        .iter()
        .enumerate()
        .map(|(n, s)| {
            format!(
                "<sheet name=\"{}\" sheetId=\"{1}\" r:id=\"rId{1}\"/>",
                esc(s),
                n + 1
            )
        })
        .collect();
    let rels: String = (1..=names.len()).map(|n| format!("<Relationship Id=\"rId{n}\" Type=\"{REL}/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>")).collect();
    let types: String = (1..=names.len()).map(|n| format!("<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>")).collect();
    let money = |s: &str, id: usize| {
        format!("<numFmt numFmtId=\"{id}\" formatCode=\"&quot;{s}&quot;#,##0.00\"/>")
    };
    let xf = |fmt: usize, font: usize| {
        format!(
            "<xf numFmtId=\"{fmt}\" fontId=\"{font}\" fillId=\"0\" borderId=\"0\" xfId=\"0\"{}{}/>",
            if fmt > 0 {
                " applyNumberFormat=\"1\""
            } else {
                ""
            },
            if font > 0 { " applyFont=\"1\"" } else { "" }
        )
    };
    let styles = format!(
        "{XML}<styleSheet {S}><numFmts count=\"5\"><numFmt numFmtId=\"164\" formatCode=\"yyyy\\-mm\\-dd\"/>{}{}{}{}</numFmts><fonts count=\"2\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font><font><b/><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts><fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills><borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"10\">{}{}{}{}{}{}{}{}{}{}</cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>",
        money("₹", 166), money("$", 167), money("€", 168), money("£", 169),
        xf(0, 0), xf(0, 1), xf(164, 0), xf(10, 0), xf(4, 0), xf(166, 0), xf(167, 0), xf(168, 0), xf(169, 0), xf(3, 0)
    );
    let n = names.len();
    let mut all: Vec<(&str, String)> = vec![
        ("[Content_Types].xml", format!("{XML}<Types xmlns=\"{PKG}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>{types}</Types>")),
        ("_rels/.rels", format!("{XML}<Relationships xmlns=\"{PKG}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>")),
        ("xl/workbook.xml", format!("{XML}<workbook {S}><bookViews><workbookView/></bookViews><sheets>{list}</sheets><calcPr calcId=\"0\" fullCalcOnLoad=\"1\"/></workbook>")),
        ("xl/_rels/workbook.xml.rels", format!("{XML}<Relationships xmlns=\"{PKG}/relationships\">{rels}<Relationship Id=\"rId{}\" Type=\"{REL}/styles\" Target=\"styles.xml\"/></Relationships>", n + 1)),
        ("xl/styles.xml", styles),
    ];
    for (name, text) in &parts {
        all.push((name, text.clone()));
    }
    Ok(zip_of(&all))
}

// ── Writing PowerPoint ───────────────────────────────────────────────────────

/// Slides from Markdown: every heading of the first two levels, or a line ---, starts one.
fn slides_of(md: &str) -> Vec<(String, Vec<(usize, String)>)> {
    let mut out: Vec<(String, Vec<(usize, String)>)> = Vec::new();
    for b in blocks(md) {
        let line = match b {
            Block::Heading(1 | 2, t) => {
                out.push((t, vec![]));
                continue;
            }
            Block::Rule | Block::PageBreak => {
                if out
                    .last()
                    .is_some_and(|s| !s.0.is_empty() || !s.1.is_empty())
                {
                    out.push((String::new(), vec![]));
                }
                continue;
            }
            Block::Heading(_, t) => vec![(0, format!("**{t}**"))],
            Block::Para(t) | Block::Quote(t) | Block::Code(t) => {
                t.lines().map(|l| (0, l.to_owned())).collect()
            }
            Block::Item(l, _, t) => vec![(l, t)],
            Block::Table(rows) => rows.iter().map(|r| (0, r.join("  |  "))).collect(),
        };
        match out.last_mut() {
            // "---" and then "## Title": one new slide, not two.
            Some(s) => s.1.extend(line),
            None => out.push((String::new(), line)),
        }
    }
    let mut merged: Vec<(String, Vec<(usize, String)>)> = Vec::new();
    for s in out {
        if s.0.is_empty() && s.1.is_empty() {
            continue;
        }
        merged.push(s);
    }
    merged
}

pub fn pptx_from(markdown: &str) -> Result<Vec<u8>> {
    const P: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
    const GROUP: &str = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";
    let slides = slides_of(markdown);
    if slides.is_empty() {
        bail!("no slides found. Start each slide with `# Title`, then its points as `- ` lines");
    }
    let shape = |id: usize, kind: &str, idx: &str, place: (u32, u32, u32, u32), body: &str| {
        format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{kind} {id}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"{kind}\"{idx}/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/>{body}</p:txBody></p:sp>",
            place.0, place.1, place.2, place.3
        )
    };
    let title_at = (838_200, 365_125, 10_515_600, 1_000_000);
    let body_at = (838_200, 1_500_000, 10_515_600, 4_700_000);
    let runs = |t: &str, size: usize, bold: bool| -> String {
        inline(t)
            .iter()
            .map(|r| {
                format!(
                    "<a:r><a:rPr lang=\"en-US\" sz=\"{size}\"{}{} dirty=\"0\"/><a:t>{}</a:t></a:r>",
                    if r.bold || bold { " b=\"1\"" } else { "" },
                    if r.italic { " i=\"1\"" } else { "" },
                    esc(&r.text.replace('\n', " "))
                )
            })
            .collect()
    };
    let mut parts: Vec<(String, String)> = Vec::new();
    for (n, (title, lines)) in slides.iter().enumerate() {
        // Much text gets smaller letters instead of running off the slide.
        let load: usize = lines.iter().map(|(_, t)| 1 + t.chars().count() / 75).sum();
        let size = if load <= 8 {
            2400
        } else if load <= 12 {
            2000
        } else if load <= 18 {
            1600
        } else {
            1200
        };
        let mut body: String = lines
            .iter()
            .map(|(l, t)| format!("<a:p><a:pPr marL=\"{}\" indent=\"-285750\" lvl=\"{l}\"><a:buFont typeface=\"Arial\"/><a:buChar char=\"•\"/></a:pPr>{}</a:p>", 342_900 + 400_000 * l, runs(t, size, false)))
            .collect();
        if body.is_empty() {
            body = "<a:p><a:endParaRPr lang=\"en-US\"/></a:p>".into();
        }
        let head = format!(
            "<a:p>{}</a:p>",
            if title.is_empty() {
                "<a:endParaRPr lang=\"en-US\"/>".into()
            } else {
                runs(title, 3600, true)
            }
        );
        parts.push((
            format!("ppt/slides/slide{}.xml", n + 1),
            format!("{XML}<p:sld {P}><p:cSld><p:spTree>{GROUP}{}{}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>", shape(2, "title", "", title_at, &head), shape(3, "body", " idx=\"1\"", body_at, &body)),
        ));
        parts.push((format!("ppt/slides/_rels/slide{}.xml.rels", n + 1), format!("{XML}<Relationships xmlns=\"{PKG}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/></Relationships>")));
    }
    let count = slides.len();
    let blank = "<a:p><a:r><a:rPr lang=\"en-US\"/><a:t>Text</a:t></a:r></a:p>";
    let tree = format!("<p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg><p:spTree>{GROUP}{}{}</p:spTree></p:cSld>", shape(2, "title", "", title_at, blank), shape(3, "body", " idx=\"1\"", body_at, blank));
    let levels = |size: usize| -> String {
        (1..=5).map(|l| format!("<a:lvl{l}pPr marL=\"{}\" algn=\"l\"><a:defRPr sz=\"{size}\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/><a:cs typeface=\"+mn-cs\"/></a:defRPr></a:lvl{l}pPr>", 400_000 * (l - 1))).collect()
    };
    let master = format!("{XML}<p:sldMaster {P}>{tree}<p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle>{}</p:titleStyle><p:bodyStyle>{}</p:bodyStyle><p:otherStyle>{}</p:otherStyle></p:txStyles></p:sldMaster>", levels(3600), levels(2400), levels(1800));
    let layout = format!("{XML}<p:sldLayout {P} type=\"obj\" preserve=\"1\">{}<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>", tree.replace("<p:cSld>", "<p:cSld name=\"Title and Content\">"));
    let color = |n: &str, v: &str| format!("<a:{n}><a:srgbClr val=\"{v}\"/></a:{n}>");
    let colors: String = [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "44546A"),
        ("lt2", "E7E6E6"),
        ("accent1", "4472C4"),
        ("accent2", "ED7D31"),
        ("accent3", "A5A5A5"),
        ("accent4", "FFC000"),
        ("accent5", "5B9BD5"),
        ("accent6", "70AD47"),
        ("hlink", "0563C1"),
        ("folHlink", "954F72"),
    ]
    .iter()
    .map(|(n, v)| color(n, v))
    .collect();
    let fill = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>";
    let line = format!("<a:ln w=\"6350\">{fill}</a:ln>");
    let font = |n: &str| {
        format!("<a:{n}><a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"Nirmala UI\"/></a:{n}>")
    };
    let theme = format!("{XML}<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"Plain\"><a:themeElements><a:clrScheme name=\"Plain\">{colors}</a:clrScheme><a:fontScheme name=\"Plain\">{}{}</a:fontScheme><a:fmtScheme name=\"Plain\"><a:fillStyleLst>{}</a:fillStyleLst><a:lnStyleLst>{}</a:lnStyleLst><a:effectStyleLst>{}</a:effectStyleLst><a:bgFillStyleLst>{}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>", font("majorFont"), font("minorFont"), fill.repeat(3), line.repeat(3), "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3), fill.repeat(3));
    let ids: String = (0..count)
        .map(|n| format!("<p:sldId id=\"{}\" r:id=\"rId{}\"/>", 256 + n, n + 2))
        .collect();
    let rels: String = (0..count)
        .map(|n| {
            format!(
                "<Relationship Id=\"rId{}\" Type=\"{REL}/slide\" Target=\"slides/slide{}.xml\"/>",
                n + 2,
                n + 1
            )
        })
        .collect();
    let types: String = (1..=count).map(|n| format!("<Override PartName=\"/ppt/slides/slide{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>")).collect();
    let ct = "application/vnd.openxmlformats-officedocument";
    let mut all: Vec<(&str, String)> = vec![
        ("[Content_Types].xml", format!("{XML}<Types xmlns=\"{PKG}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/ppt/presentation.xml\" ContentType=\"{ct}.presentationml.presentation.main+xml\"/><Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"{ct}.presentationml.slideMaster+xml\"/><Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"{ct}.presentationml.slideLayout+xml\"/><Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"{ct}.theme+xml\"/>{types}</Types>")),
        ("_rels/.rels", format!("{XML}<Relationships xmlns=\"{PKG}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"ppt/presentation.xml\"/></Relationships>")),
        ("ppt/presentation.xml", format!("{XML}<p:presentation {P}><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx=\"12192000\" cy=\"6858000\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>")),
        ("ppt/_rels/presentation.xml.rels", format!("{XML}<Relationships xmlns=\"{PKG}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/>{rels}<Relationship Id=\"rId{}\" Type=\"{REL}/theme\" Target=\"theme/theme1.xml\"/></Relationships>", count + 2)),
        ("ppt/slideMasters/slideMaster1.xml", master),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels", format!("{XML}<Relationships xmlns=\"{PKG}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/><Relationship Id=\"rId2\" Type=\"{REL}/theme\" Target=\"../theme/theme1.xml\"/></Relationships>")),
        ("ppt/slideLayouts/slideLayout1.xml", layout),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", format!("{XML}<Relationships xmlns=\"{PKG}/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/slideMaster\" Target=\"../slideMasters/slideMaster1.xml\"/></Relationships>")),
        ("ppt/theme/theme1.xml", theme),
    ];
    for (name, text) in &parts {
        all.push((name, text.clone()));
    }
    Ok(zip_of(&all))
}

// ── Writing PDF ──────────────────────────────────────────────────────────────

fn html_runs(text: &str) -> String {
    inline(text)
        .iter()
        .map(|r| {
            let mut t = esc(&r.text).replace('\n', "<br>");
            for (on, tag) in [
                (r.code, "code"),
                (r.bold, "b"),
                (r.italic, "i"),
                (r.strike, "s"),
            ] {
                if on {
                    t = format!("<{tag}>{t}</{tag}>");
                }
            }
            match r
                .link
                .as_ref()
                .filter(|u| u.contains("://") || u.starts_with("mailto:"))
            {
                Some(u) => format!("<a href=\"{}\">{t}</a>", esc(u)),
                None => t,
            }
        })
        .collect()
}

pub fn html_from(markdown: &str) -> String {
    let mut body = String::new();
    let mut lists: Vec<&str> = Vec::new();
    for b in blocks(markdown) {
        let keep = if let Block::Item(l, ..) = &b {
            l + 1
        } else {
            0
        };
        while lists.len() > keep {
            body.push_str(&format!("</{}>", lists.pop().unwrap_or("ul")));
        }
        // Points after numbers on the same level are another list.
        if let Block::Item(_, n, _) = &b {
            let tag = if *n > 0 { "ol" } else { "ul" };
            if lists.len() == keep && lists.last().is_some_and(|l| *l != tag) {
                body.push_str(&format!("</{}>", lists.pop().unwrap_or("ul")));
            }
        }
        match b {
            Block::Heading(l, t) => body.push_str(&format!("<h{l}>{}</h{l}>\n", html_runs(&t))),
            Block::Para(t) => body.push_str(&format!("<p>{}</p>\n", html_runs(&t))),
            Block::Quote(t) => {
                body.push_str(&format!("<blockquote>{}</blockquote>\n", html_runs(&t)))
            }
            Block::Code(t) => body.push_str(&format!("<pre>{}</pre>\n", esc(&t))),
            Block::Rule => body.push_str("<hr>\n"),
            Block::PageBreak => body.push_str("<div style=\"page-break-after:always\"></div>\n"),
            Block::Item(_, n, t) => {
                let tag = if n > 0 { "ol" } else { "ul" };
                while lists.len() < keep {
                    lists.push(tag);
                    body.push_str(&format!("<{tag}>"));
                }
                let value = if n > 0 {
                    format!(" value=\"{n}\"")
                } else {
                    String::new()
                };
                body.push_str(&format!("<li{value}>{}</li>\n", html_runs(&t)));
            }
            Block::Table(rows) => {
                body.push_str("<table>");
                for (n, r) in rows.iter().enumerate() {
                    let tag = if n == 0 { "th" } else { "td" };
                    body.push_str("<tr>");
                    for c in r {
                        body.push_str(&format!("<{tag}>{}</{tag}>", html_runs(c)));
                    }
                    body.push_str("</tr>");
                }
                body.push_str("</table>\n");
            }
        }
    }
    while let Some(l) = lists.pop() {
        body.push_str(&format!("</{l}>"));
    }
    format!("<!doctype html><meta charset=\"utf-8\"><style>@page{{size:A4;margin:20mm 18mm}}body{{font:11pt/1.5 Calibri,'Segoe UI','Nirmala UI',sans-serif;color:#111}}h1{{font-size:20pt}}h2{{font-size:16pt}}h3{{font-size:13pt}}h1,h2,h3,h4{{line-height:1.25;margin:1.1em 0 .4em;break-after:avoid}}p{{margin:.5em 0}}table{{border-collapse:collapse;width:100%;margin:.8em 0}}th,td{{border:1px solid #bbb;padding:4px 8px;text-align:left;vertical-align:top}}th{{background:#f2f2f2}}tr{{break-inside:avoid}}pre,code{{font-family:Consolas,monospace;font-size:10pt}}pre{{background:#f5f5f5;padding:8px;white-space:pre-wrap}}blockquote{{margin:.5em 0 .5em 1.5em;color:#555;font-style:italic}}a{{color:#0563c1}}hr{{border:0;border-top:1px solid #aaa}}</style><body>{body}")
}

/// Markdown printed to a PDF by the browser that is already on the PC.
async fn pdf_from(markdown: &str) -> Result<Vec<u8>> {
    let browser = crate::ghosttab::launch::executable()
        .context("making a PDF needs Chrome or Edge; write a .docx instead")?;
    let dir = std::env::temp_dir().join(format!("ghost-pdf-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir)?;
    let (page, out) = (dir.join("page.html"), dir.join("out.pdf"));
    std::fs::write(&page, html_from(markdown))?;
    let mut cmd = tokio::process::Command::new(browser);
    cmd.args([
        "--headless=new",
        "--disable-gpu",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--no-pdf-header-footer",
    ])
    .arg(format!("--user-data-dir={}", dir.join("profile").display()))
    .arg(format!("--print-to-pdf={}", out.display()))
    .arg(format!(
        "file:///{}",
        page.to_string_lossy()
            .replace('\\', "/")
            .replace(' ', "%20")
    ))
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let done = tokio::time::timeout(std::time::Duration::from_secs(60), cmd.status()).await;
    let bytes = std::fs::read(&out).ok().filter(|b| b.starts_with(b"%PDF"));
    let _ = std::fs::remove_dir_all(&dir);
    done.context("the browser did not finish printing the PDF")??;
    bytes.context("the browser did not print the PDF; write a .docx instead")
}

/// The bytes of a document, from the text a model wrote for it.
pub async fn make(path: &Path, content: &str) -> Result<Vec<u8>> {
    if content.trim().is_empty() {
        bail!("the document would be empty; give its text in `content`");
    }
    match extension(path).as_str() {
        "docx" => Ok(docx_from(content)),
        "xlsx" => xlsx_from(content),
        "pptx" => pptx_from(content),
        "pdf" => pdf_from(content).await,
        e => bail!(".{e} is not a kind of document Ghost can make"),
    }
}

/// One line on what is really in a document just written.
pub fn summary(path: &Path) -> String {
    match read(path) {
        Ok(Some(t)) => {
            let heads: BTreeMap<usize, &str> = t
                .lines()
                .enumerate()
                .filter(|(_, l)| l.starts_with("## ") || l.starts_with("--- page "))
                .collect();
            let first: Vec<&str> = heads
                .values()
                .take(6)
                .map(|l| l.trim_matches(['#', '-', ' ']))
                .collect();
            format!(
                "Read back: {} characters of text{}.",
                t.chars().count(),
                if first.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", first.join("; "))
                }
            )
        }
        Ok(None) => String::new(),
        Err(e) => format!("But it cannot be read back: {e:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ghost-doc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    const MD: &str = "# रिपोर्ट Report\n\nFirst **bold** and *thin* text with a [link](https://example.com/a?b=1&c=2).\nSecond line, snake_case_name and 2 * 3 * 4.\n\n## Steps\n\n1. one\n2. two\n   - inner\n\n- dot\n\n1. again\n\n| Item | Price |\n|---|---:|\n| Pen & ink | ₹120 |\n| Book \\| pad | 45 |\n\n```\nlet x = 1 < 2;\n```\n\n> said so\n\n---\n\nEnd";

    #[test]
    fn word_there_and_back() {
        let p = tmp("a.docx", &docx_from(MD));
        let t = read(&p).unwrap().unwrap();
        for part in [
            "# रिपोर्ट Report",
            "First bold and thin text with a link.",
            "Second line, snake_case_name and 2 * 3 * 4.",
            "## Steps",
            "1. one",
            "2. two",
            "  - inner",
            "- dot",
            "1. again",
            "| Item | Price |",
            "| Pen & ink | ₹120 |",
            "| Book \\| pad | 45 |",
            "let x = 1 < 2;",
            "said so",
            "End",
        ] {
            assert!(t.contains(part), "{part:?} not in\n{t}");
        }
        assert_eq!(t.matches("1. ").count(), 2, "{t}");
        assert!(summary(&p).starts_with("Read back:"));
    }

    #[test]
    fn excel_there_and_back() {
        let csv = "Name,Qty,Price,When,Share,Phone,Sum\n\"Pen, blue\",12,\"1,299.50\",2026-12-01,25%,09876543210,=B2*2\nBook,3,₹450.5,2026-01-31,7.5%,+91 98,TRUE\n## Second\na;b\n1;0.30000000000000004";
        let t = read(&tmp("a.xlsx", &xlsx_from(csv).unwrap()))
            .unwrap()
            .unwrap();
        for part in [
            "## Sheet \"Sheet1\": 3 rows, 7 columns",
            "row: A | B | C | D | E | F | G",
            "1: Name | Qty | Price | When | Share | Phone | Sum",
            "2: Pen, blue | 12 | 1299.5 | 2026-12-01 | 25% | 09876543210 | =B2*2",
            "3: Book | 3 | 450.5 | 2026-01-31 | 7.5% | +91 98 | TRUE",
            "## Sheet \"Second\": 2 rows, 2 columns",
            "2: 1 | 0.3",
        ] {
            assert!(t.contains(part), "{part:?} not in\n{t}");
        }
        let t = read(&tmp(
            "b.xlsx",
            &xlsx_from("# Costs\n\n| a | b |\n|---|---|\n| x | 2 |\n\n# More\n| c |\n|---|\n| 5 |")
                .unwrap(),
        ))
        .unwrap()
        .unwrap();
        assert!(
            t.contains("## Sheet \"Costs\": 2 rows, 2 columns")
                && t.contains("## Sheet \"More\": 2 rows, 1 columns"),
            "{t}"
        );
        let t = read(&tmp(
            "c.xlsx",
            &xlsx_from("[{\"n\":\"x\",\"v\":1},{\"n\":\"y\",\"z\":null}]").unwrap(),
        ))
        .unwrap()
        .unwrap();
        assert!(t.contains("1: n | v | z") || t.contains("1: n | v"), "{t}");
        assert!(xlsx_from("").is_err());
        assert_eq!(
            (
                column_name(0),
                column_name(26),
                column_name(701),
                column_of("AB12")
            ),
            ("A".into(), "AA".into(), "ZZ".into(), Some(27))
        );
        assert_eq!(
            excel_date(46357.5, false).as_deref(),
            Some("2026-12-01 12:00")
        );
        assert!(
            look_of("[$-409]d\\-mmm\\-yy") == Look::Date
                && look_of("\"days\" 0") == Look::Plain
                && look_of("0.0%") == Look::Percent
                && look_of("General") == Look::Plain
                && look_of("#,##0.00") == Look::Plain
        );
    }

    #[test]
    fn slides_there_and_back() {
        let t = read(&tmp("a.pptx", &pptx_from("# Intro\n- one & two\n  - deeper\n\n## Next\nplain **text**\n\n---\n\nno title here").unwrap())).unwrap().unwrap();
        for part in [
            "## Slide 1\nIntro\none & two\n  deeper",
            "## Slide 2\nNext\nplain text",
            "## Slide 3\nno title here",
        ] {
            assert!(t.contains(part), "{part:?} not in\n{t}");
        }
        assert!(pptx_from("").is_err());
    }

    #[test]
    fn lists_stay_apart_in_a_page() {
        let h = html_from("1. one\n   - inner\n2. two\n\n- dot");
        assert!(h.contains("<ol><li value=\"1\">one</li>\n<ul><li>inner</li>\n</ul><li value=\"2\">two</li>\n</ol><ul><li>dot</li>\n</ul>"), "{h}");
    }

    #[test]
    fn rich_text_and_wrong_names() {
        let r = rtf(b"{\\rtf1\\ansi{\\fonttbl{\\f0 Arial;}}{\\*\\generator x;}Hello \\b bold\\b0\\par caf\\'e9 \\u2344?\\u2350? {\\info{\\title T}}end}");
        assert_eq!(r, "Hello bold\ncafé नम end");
        let p = tmp("fake.docx", b"# just text");
        assert!(read(&p)
            .err()
            .unwrap()
            .to_string()
            .contains("not a real .docx"));
        assert!(read(&tmp("plain.txt", b"hello")).unwrap().is_none());
        assert!(
            not_a_text_name(Path::new("C:\\a.png")).is_some()
                && not_a_text_name(Path::new("C:\\a.md")).is_none()
                && not_a_text_name(Path::new("C:\\a.docx")).is_none()
        );
        assert!(
            written_as_document(Path::new("C:\\A.DOCX"))
                && !written_as_document(Path::new("C:\\a.csv"))
        );
        // Rubbish never panics.
        let good = docx_from(MD);
        for cut in (0..good.len()).step_by(37) {
            let _ = read(&tmp("cut.docx", &good[..cut]));
        }
    }
}
