//! Ghost's way of working, kept in code so it does not depend on how clever the
//! model is. Small models plan vaguely, answer in broken JSON, announce work
//! instead of doing it, repeat a failing call and report success too early. Each
//! of those is handled here: plans are repaired and linted, results are checked
//! by code, tool errors come back with the way out, and unfinished answers are
//! sent back to be finished.
//!
//! Pure logic only (no database, network or model calls), so it can be tested alone.

use anyhow::{bail, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

// ── Reading structured answers ───────────────────────────────────────────────

/// Drop a reasoning model's `<think>` block; only what follows is the answer.
pub fn strip_thinking(raw: &str) -> String {
    let mut s = raw.to_owned();
    for (open, close) in [("<think>", "</think>"), ("<thinking>", "</thinking>")] {
        while let Some(end) = s.find(close) {
            let start = s[..end].find(open).unwrap_or(0);
            s.replace_range(start..end + close.len(), "");
        }
    }
    s
}

/// Every complete top-level `{…}` in the text, plus whether one was left open.
fn json_objects(s: &str) -> (Vec<&str>, bool) {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut open = false;
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'{' {
            i += 1;
            continue;
        }
        let (mut depth, mut in_str, mut esc, mut end) = (0usize, false, false, None);
        for (k, &c) in b.iter().enumerate().skip(i) {
            if in_str {
                match c {
                    _ if esc => esc = false,
                    b'\\' => esc = true,
                    b'"' => in_str = false,
                    _ => {}
                }
                continue;
            }
            match c {
                b'"' => in_str = true,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(k + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        match end {
            Some(e) => {
                out.push(&s[i..e]);
                i = e;
            }
            None => {
                // A real object that was cut off: nothing inside it stands alone.
                let next = b[i + 1..].iter().find(|c| !c.is_ascii_whitespace());
                if matches!(next, None | Some(b'"') | Some(b'}')) {
                    open = true;
                    break;
                }
                i += 1; // a stray brace in prose
            }
        }
    }
    (out, open)
}

/// Remove commas directly before a closing bracket (outside strings).
fn drop_trailing_commas(s: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(s.len());
    let (mut in_str, mut esc) = (false, false);
    for c in s.chars() {
        if in_str {
            match c {
                _ if esc => esc = false,
                '\\' => esc = true,
                '"' => in_str = false,
                _ => {}
            }
        } else if c == '"' {
            in_str = true;
        } else if c == '}' || c == ']' {
            while out.last().is_some_and(|l| l.is_whitespace()) {
                out.pop();
            }
            if out.last() == Some(&',') {
                out.pop();
            }
        }
        out.push(c);
    }
    out.into_iter().collect()
}

/// Whether the quote at `i` can be the end of the string it stands in. `key` is true
/// when that string is an object key, `in_object` when it stands inside an object.
fn ends_string(c: &[char], i: usize, key: bool, in_object: bool) -> bool {
    let next = |from: usize| (from..c.len()).find(|k| !c[*k].is_whitespace());
    let Some(a) = next(i + 1) else { return true };
    if key {
        return c[a] == ':';
    }
    match c[a] {
        '}' | ']' => next(a + 1).is_none_or(|b| matches!(c[b], ',' | '}' | ']')),
        ',' => {
            let Some(b) = next(a + 1) else { return true };
            if in_object {
                // Only another `"key":` (or the end) may follow a value.
                return match c[b] {
                    '}' => true,
                    '"' => (b + 1..c.len().min(b + 80))
                        .find(|k| c[*k] == '"')
                        .is_some_and(|q| next(q + 1).is_some_and(|n| c[n] == ':')),
                    _ => false,
                };
            }
            let word: String = c[b..]
                .iter()
                .take_while(|x| x.is_ascii_alphabetic())
                .collect();
            matches!(c[b], '"' | '{' | '[' | ']' | '-')
                || c[b].is_ascii_digit()
                || matches!(word.as_str(), "true" | "false" | "null")
        }
        _ => false,
    }
}

/// Put right what models get wrong inside JSON strings: quotes they did not escape,
/// real line breaks, Windows paths with single backslashes, Python's True/False/None.
fn mend_strings(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 32);
    let mut stack: Vec<char> = Vec::new();
    let mut key_next = false;
    let (mut in_str, mut key, mut path, mut i) = (false, false, false, 0);
    while i < c.len() {
        let ch = c[i];
        if !in_str {
            match ch {
                '"' => {
                    in_str = true;
                    key = key_next;
                    // `"C:\temp`: in a path with single backslashes, `\t` is not a tab.
                    path = c.get(i + 1).is_some_and(char::is_ascii_alphabetic)
                        && c.get(i + 2) == Some(&':')
                        && c.get(i + 3) == Some(&'\\')
                        && c.get(i + 4) != Some(&'\\');
                }
                '{' => {
                    stack.push('{');
                    key_next = true;
                }
                '[' => {
                    stack.push('[');
                    key_next = false;
                }
                '}' | ']' => {
                    stack.pop();
                    key_next = false;
                }
                ',' => key_next = stack.last() == Some(&'{'),
                ':' => key_next = false,
                _ => {}
            }
            let literal = [("True", "true"), ("False", "false"), ("None", "null")]
                .iter()
                .find(|(w, _)| {
                    let w: Vec<char> = w.chars().collect();
                    c[i..].starts_with(&w)
                        && !c.get(i + w.len()).is_some_and(|x| x.is_alphanumeric())
                        && (i == 0 || !c[i - 1].is_alphanumeric())
                });
            match literal {
                Some((from, to)) => {
                    out.push_str(to);
                    i += from.len();
                }
                None => {
                    out.push(ch);
                    i += 1;
                }
            }
            continue;
        }
        match ch {
            '\\' => {
                let n = c.get(i + 1).copied();
                let hex = n == Some('u')
                    && c.len() > i + 5
                    && c[i + 2..i + 6].iter().all(char::is_ascii_hexdigit);
                let valid = if path {
                    matches!(n, Some('"' | '\\'))
                } else {
                    hex || matches!(n, Some('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't'))
                };
                if valid {
                    out.push('\\');
                    out.extend(n);
                    i += 2;
                } else {
                    out.push_str("\\\\");
                    i += 1;
                }
                continue;
            }
            '"' if ends_string(&c, i, key, stack.last() == Some(&'{')) => {
                in_str = false;
                key_next = false;
                out.push('"');
            }
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            x if (x as u32) < 0x20 => {}
            x => out.push(x),
        }
        i += 1;
    }
    out
}

/// Read one JSON object out of a model's reply, whatever it wrapped it in.
/// Two different objects that both fit are refused: quoted text must not be able
/// to stand in for the model's own answer.
pub fn parse_json<T: DeserializeOwned>(raw: &str) -> Result<T> {
    let text = strip_thinking(raw);
    let first = match parse_objects::<T>(&text) {
        Ok(v) => return Ok(v),
        // Each of them reads well, so there is nothing to mend; only to choose, which is not ours.
        Err(e) if e.to_string().contains("different ones") => return Err(e),
        Err(e) => e,
    };
    let mended = match (text.find('{'), text.rfind('}')) {
        (Some(a), Some(b)) if a < b => mend_strings(&text[a..=b]),
        _ => return Err(first),
    };
    parse_objects::<T>(&mended).map_err(|_| first)
}

fn parse_objects<T: DeserializeOwned>(text: &str) -> Result<T> {
    let (objects, open) = json_objects(text);
    let mut fits: Vec<Value> = Vec::new();
    let mut err = None;
    for o in objects {
        let v = serde_json::from_str::<Value>(o)
            .or_else(|_| serde_json::from_str::<Value>(&drop_trailing_commas(o)));
        match v {
            Ok(v) => match serde_json::from_value::<T>(v.clone()) {
                Ok(_) if !fits.contains(&v) => fits.push(v),
                Ok(_) => {}
                Err(e) => err = Some(e.to_string()),
            },
            Err(e) => err = Some(e.to_string()),
        }
    }
    if open {
        bail!("the JSON was cut off (EOF while parsing)");
    }
    match fits.len() {
        1 => Ok(serde_json::from_value(fits.remove(0))?),
        0 => bail!(
            "expected one JSON object: {}",
            err.unwrap_or_else(|| "none found".into())
        ),
        n => bail!("expected one JSON object, found {n} different ones"),
    }
}

/// `<parameter name="k">v</parameter>` and `<parameter=k>v</parameter>`.
fn tagged_arguments(inner: &str) -> Map<String, Value> {
    let mut out = Map::new();
    let mut rest = inner;
    while let Some(p) = rest.find("<parameter") {
        let after = &rest[p + "<parameter".len()..];
        let Some(close) = after.find('>') else { break };
        let name = after[..close]
            .trim()
            .trim_start_matches("name")
            .trim_start_matches('=')
            .trim()
            .trim_matches(['"', '\''])
            .to_owned();
        let body = &after[close + 1..];
        let end = body.find("</parameter>").unwrap_or(body.len());
        let value = body[..end].trim_matches(['\n', '\r']);
        if !name.is_empty() {
            let v = match value.trim_start().chars().next() {
                Some('{' | '[') => serde_json::from_str(value.trim())
                    .unwrap_or_else(|_| Value::String(value.to_owned())),
                _ => Value::String(value.to_owned()),
            };
            out.insert(name, v);
        }
        rest = &body[end..];
    }
    out
}

/// Tool calls a model wrote into its text because its server did not turn them into real
/// ones. Returns the text before them and the calls. Only known tools, and only when the
/// message ends with the calls: an example in the middle of an explanation is not a call.
pub fn written_tool_calls(
    text: &str,
    known: &dyn Fn(&str) -> bool,
) -> Option<(String, Vec<(String, Value)>)> {
    let text = strip_thinking(text);
    let call_of = |v: &Value| -> Option<(String, Value)> {
        let o = v.as_object()?;
        let name = first_text(o, &["name", "tool", "function"]);
        let args = o
            .get("arguments")
            .or(o.get("parameters"))
            .or(o.get("input"))?;
        let args = match args {
            Value::String(s) => serde_json::from_str(s).ok()?,
            other => other.clone(),
        };
        (known(&name) && args.is_object()).then_some((name, args))
    };
    // The whole message is one call in JSON.
    let bare = text
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    if bare.starts_with('{') && bare.ends_with('}') {
        if let Some(c) = parse_json::<Value>(bare).ok().and_then(|v| call_of(&v)) {
            return Some((String::new(), vec![c]));
        }
    }
    let mut calls = Vec::new();
    let (mut first, mut last) = (None, 0);
    let mut at = 0;
    while at < text.len() {
        let next = [
            ("<tool_call>", "</tool_call>"),
            ("<invoke name=", "</invoke>"),
            ("<function=", "</function>"),
        ]
        .into_iter()
        .filter_map(|(open, close)| text[at..].find(open).map(|p| (at + p, open, close)))
        .min_by_key(|(p, ..)| *p);
        let Some((start, open, close)) = next else {
            break;
        };
        let inner_at = start + open.len();
        let (inner_end, end) = match text[inner_at..].find(close) {
            Some(p) => (inner_at + p, inner_at + p + close.len()),
            None => (text.len(), text.len()),
        };
        let inner = &text[inner_at..inner_end];
        let found = if open == "<tool_call>" {
            if inner.trim_start().starts_with('{') {
                parse_json::<Value>(inner).ok().and_then(|v| call_of(&v))
            } else {
                // Other tags inside: look at them next.
                at = inner_at;
                first.get_or_insert(start);
                continue;
            }
        } else {
            inner.split_once('>').and_then(|(name, body)| {
                let name = name.trim().trim_matches(['"', '\'']).to_owned();
                known(&name).then(|| (name, Value::Object(tagged_arguments(body))))
            })
        };
        if let Some(c) = found {
            first.get_or_insert(start);
            calls.push(c);
            last = end;
        }
        at = end;
    }
    let tail: String = text
        .get(last..)
        .unwrap_or_default()
        .replace("</tool_call>", "")
        .replace("</minimax:tool_call>", "");
    if calls.is_empty() || tail.trim().chars().count() > 80 {
        return None;
    }
    let before = text[..first.unwrap_or(0)]
        .trim()
        .trim_end_matches("<minimax:tool_call>")
        .trim()
        .to_owned();
    Some((before, calls))
}

// ── What kind of request is this ─────────────────────────────────────────────

pub fn words(s: &str) -> Vec<String> {
    // Devanagari vowel signs are not alphanumeric, so split on separators instead.
    s.to_lowercase()
        .split(|c: char| {
            c.is_whitespace()
                || (c.is_ascii_punctuation() && c != '\'')
                || matches!(c, '।' | '“' | '”' | '…')
        })
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether a word is a path, a file name or a link: `E:\notes\a.txt`, `report.pdf`, `https://…`.
fn is_place(word: &str) -> bool {
    let w = word
        .trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '!' | '?'
            )
        })
        .trim_end_matches(['.', ':', '।']);
    let file_name = w.rsplit_once('.').is_some_and(|(stem, end)| {
        stem.ends_with(|c: char| c.is_alphanumeric() || matches!(c, ')' | '_' | '-'))
            && (1..=5).contains(&end.len())
            && end.starts_with(|c: char| c.is_ascii_alphabetic())
            && end.chars().all(|c| c.is_ascii_alphanumeric())
    });
    w.contains('\\') || w.contains(":/") || w.starts_with("~/") || w.starts_with("./") || file_name
}

/// The words of a request with each path, file name and link as one plain word. A long path
/// is not a long request, and a folder called "project" is no project to be done.
fn own_words(request: &str) -> Vec<String> {
    let said: Vec<&str> = request
        .split_whitespace()
        .map(|w| if is_place(w) { "file" } else { w })
        .collect();
    words(&said.join(" "))
}

const SMALL_TALK: &[&str] = &[
    "hi",
    "hello",
    "hey",
    "hii",
    "helo",
    "thanks",
    "thank",
    "you",
    "ok",
    "okay",
    "good",
    "morning",
    "evening",
    "night",
    "bye",
    "nice",
    "great",
    "cool",
    "wow",
    "yes",
    "no",
    "yo",
    "ghost",
    "bro",
    "there",
    "namaste",
    "shukriya",
    "dhanyavad",
    "accha",
    "acha",
    "theek",
    "thik",
    "hai",
    "haan",
    "nahi",
    "bhai",
    "kaise",
    "ho",
    "kya",
    "haal",
    "how",
    "are",
    "नमस्ते",
    "हेलो",
    "हाय",
    "हैलो",
    "धन्यवाद",
    "शुक्रिया",
    "थैंक्यू",
    "ठीक",
    "है",
    "हाँ",
    "हां",
    "नहीं",
    "अच्छा",
    "ओके",
    "भाई",
    "कैसे",
    "हो",
    "क्या",
    "हाल",
    "चाल",
    "तुम",
    "आप",
    "हैं",
    "बढ़िया",
    "सही",
];

const QUESTION_START: &[&str] = &[
    "what",
    "what's",
    "who",
    "who's",
    "when",
    "where",
    "why",
    "how",
    "which",
    "is",
    "are",
    "does",
    "do",
    "did",
    "can",
    "kya",
    "kaun",
    "kab",
    "kahan",
    "kyun",
    "kyu",
    "kaise",
    "kitna",
    "kitne",
    "क्या",
    "कौन",
    "कब",
    "कहाँ",
    "कहां",
    "क्यों",
    "कैसे",
    "कितना",
    "कितने",
    "कितनी",
    "कौनसा",
];

/// Words that ask for work, in English, Hindi and Hinglish.
const WORK: &[&str] = &[
    "open",
    "launch",
    "start",
    "close",
    "quit",
    "kill",
    "send",
    "reply",
    "download",
    "install",
    "play",
    "pause",
    "click",
    "type",
    "press",
    "browse",
    "navigate",
    "run",
    "execute",
    "create",
    "write",
    "edit",
    "delete",
    "move",
    "rename",
    "fix",
    "deploy",
    "schedule",
    "set",
    "change",
    "switch",
    "focus",
    "check",
    "find",
    "test",
    "scan",
    "register",
    "analyze",
    "analyse",
    "compare",
    "make",
    "build",
    "update",
    "remove",
    "add",
    "search",
    "research",
    "investigate",
    "buy",
    "book",
    "prepare",
    "generate",
    "convert",
    "summarize",
    "summarise",
    "translate",
    "collect",
    "list",
    "review",
    "audit",
    "monitor",
    "track",
    "upload",
    "post",
    "submit",
    "fill",
    "login",
    "log",
    "sign",
    "setup",
    "configure",
    "solve",
    "latest",
    "news",
    "today's",
    "price",
    "report",
    "karo",
    "kardo",
    "kar",
    "karna",
    "karke",
    "kholo",
    "khol",
    "banao",
    "bana",
    "bhejo",
    "bhej",
    "chalao",
    "chala",
    "dhundo",
    "dhoondo",
    "dekho",
    "hatao",
    "lagao",
    "likho",
    "padho",
    "nikalo",
    "batao",
    "band",
    "shuru",
    "khojo",
    "करो",
    "कर",
    "करना",
    "करके",
    "कीजिए",
    "करिए",
    "करें",
    "खोलो",
    "खोल",
    "बनाओ",
    "बना",
    "बनाना",
    "भेजो",
    "भेज",
    "चलाओ",
    "चला",
    "ढूंढो",
    "ढूँढो",
    "ढूंढ",
    "ढूँढ",
    "खोजो",
    "खोज",
    "देखो",
    "हटाओ",
    "हटा",
    "लगाओ",
    "लगा",
    "लिखो",
    "लिख",
    "पढ़ो",
    "निकालो",
    "बताओ",
    "बंद",
    "शुरू",
    "डालो",
    "डाल",
    "जाओ",
    "लाओ",
    "रिसर्च",
    "चेक",
    "टेस्ट",
    "स्कैन",
    "डाउनलोड",
    "इंस्टॉल",
    "ताज़ा",
    "खबर",
];

pub fn asks_for_work(request: &str) -> bool {
    words(request).iter().any(|w| WORK.contains(&w.as_str()))
}

/// Greetings, thanks and short plain questions. Deliberately a short allow-list:
/// anything that might be a task, in any language, goes to planning instead.
pub fn is_small_talk(request: &str) -> bool {
    let t = request.trim();
    let w = words(t);
    if w.is_empty() || t.starts_with('/') || t.lines().count() > 2 {
        return false;
    }
    if w.len() <= 6 && w.iter().all(|x| SMALL_TALK.contains(&x.as_str())) {
        return true;
    }
    w.len() <= 16
        && (t.ends_with('?') || QUESTION_START.contains(&w[0].as_str()))
        && !asks_for_work(t)
}

/// One short request with one goal: "notepad kholo", "kal 9 baje yaad dilana", "write a
/// palindrome function", "Rust ya Go, short mein batao". One assistant with tools does it
/// in seconds. Planned, handed to a worker and checked, the same thing took 30 to 90
/// seconds, and the planner could pick a worse way to do it (a Windows scheduled task
/// and a script instead of Ghost's own reminder). Several jobs in one breath, long or
/// heavy work still go to planning.
pub fn is_single_step(request: &str) -> bool {
    let t = request.trim();
    let w = own_words(t);
    if w.is_empty()
        || w.len() > 22
        || t.starts_with('/')
        || t.lines().filter(|l| !l.trim().is_empty()).count() > 1
    {
        return false;
    }
    // Not needs_deep_planning's list: "Spotify app kholo" and "ek function banao" are
    // small, while its "app" and "banao" would send them to planning.
    const LONG_WORK: &[&str] = &[
        "research",
        "investigate",
        "analyze",
        "analyse",
        "audit",
        "bounty",
        "hunt",
        "strategy",
        "build",
        "develop",
        "implement",
        "automate",
        "register",
        "detailed",
        "deep",
        "रिसर्च",
    ];
    // Long when it is to be made or gone through, not when it is opened, closed or shown:
    // "saari windows minimize karo", "report.pdf kholo", "project folder dikhao".
    const LARGE: &[&str] = &[
        "report",
        "website",
        "project",
        "everything",
        "pura",
        "poora",
        "puri",
        "poori",
        "saare",
        "saari",
        "रिपोर्ट",
        "प्रोजेक्ट",
        "पूरा",
        "पूरी",
        "सारे",
        "सारा",
        "सारी",
    ];
    const AT_ONCE: &[&str] = &[
        "open",
        "close",
        "minimize",
        "minimise",
        "maximize",
        "maximise",
        "restore",
        "show",
        "play",
        "pause",
        "mute",
        "unmute",
        "screenshot",
        "kholo",
        "khol",
        "kholna",
        "band",
        "minimise",
        "dikhao",
        "dikha",
        "dikhana",
        "chalao",
        "chala",
        "roko",
        "sunao",
        "chhoti",
        "choti",
        "खोलो",
        "खोल",
        "बंद",
        "दिखाओ",
        "दिखा",
        "चलाओ",
        "चला",
        "रोको",
        "सुनाओ",
        "छोटी",
        "मिनिमाइज",
        "स्क्रीनशॉट",
    ];
    const MADE: &[&str] = &[
        "make",
        "create",
        "write",
        "fix",
        "banao",
        "bana",
        "banana",
        "likho",
        "likh",
        "taiyar",
        "theek",
        "check",
        "बनाओ",
        "बना",
        "लिखो",
        "तैयार",
        "ठीक",
        "चेक",
    ];
    let has = |list: &[&str]| w.iter().any(|x| list.contains(&x.as_str()));
    if has(LONG_WORK) || has(LARGE) && (w.len() > 10 || !has(AT_ONCE) || has(MADE)) {
        return false;
    }
    // "notepad kholo phir hello likho": two small things after each other on the same screen
    // are quicker done than planned. With more words there is more than that to do.
    let lower = t.to_lowercase();
    const NEXT: &[&str] = &["then", "also", "afterwards", "phir", "fir", "फिर"];
    const NEXT_PHRASE: &[&str] = &[
        "uske baad",
        "iske baad",
        "us ke baad",
        "is ke baad",
        "उसके बाद",
        "इसके बाद",
        "and after that",
    ];
    w.len() <= 12
        || !w.iter().skip(1).any(|x| NEXT.contains(&x.as_str()))
            && !NEXT_PHRASE.iter().any(|p| lower.contains(p))
            && !t.contains(';')
}

/// Whether the user told Ghost itself to do the work without the internet. Work about something
/// that is offline (an app that works without internet, a question about it, offline shops) is
/// not that, nor is a security job: both need the usual models.
pub fn wants_offline(request: &str) -> bool {
    const TOLD: &[&str] = &[
        "offline only",
        "only offline",
        "offline model",
        "run offline",
        "work offline",
        "stay offline",
        "local model",
        "locally only",
        "without internet",
        "without the internet",
        "without using the internet",
        "ऑफलाइन ही",
        "सिर्फ ऑफलाइन",
        "बिना इंटरनेट",
        "लोकल मॉडल",
        "internet ke bina",
        "bina internet",
        "offline hi",
        "sirf offline",
    ];
    const MADE: &[&str] = &[
        "app",
        "apps",
        "pwa",
        "game",
        "games",
        "site",
        "website",
        "page",
        "software",
        "program",
        "tool",
        "extension",
        "script",
        "plugin",
        "ऐप",
        "एप",
        "गेम",
        "वेबसाइट",
    ];
    // "games that run offline", "can it work offline"
    const ABOUT: &[&str] = &[
        "that", "which", "can", "could", "to", "it", "should", "will", "jo", "जो",
    ];
    let l = request.to_lowercase();
    let w = words(&l);
    if l.trim_end().ends_with('?')
        || w.first()
            .is_some_and(|f| QUESTION_START.contains(&f.as_str()))
        || w.iter().any(|x| MADE.contains(&x.as_str()))
    {
        return false;
    }
    TOLD.iter().any(|k| {
        l.match_indices(k).any(|(at, _)| {
            !words(&l[..at])
                .last()
                .is_some_and(|before| ABOUT.contains(&before.as_str()))
        })
    })
}

/// Whether to think before planning (understand first, then plan, then review).
pub fn needs_deep_planning(request: &str) -> bool {
    const HEAVY: &[&str] = &[
        "research",
        "investigate",
        "analyze",
        "analyse",
        "compare",
        "report",
        "audit",
        "bounty",
        "strategy",
        "build",
        "develop",
        "implement",
        "complete",
        "everything",
        "all",
        "every",
        "full",
        "detailed",
        "deep",
        "website",
        "app",
        "project",
        "automate",
        "register",
        "रिसर्च",
        "रिपोर्ट",
        "पूरा",
        "पूरी",
        "सारे",
        "सारा",
        "सब",
        "बनाओ",
        "बना",
        "प्रोजेक्ट",
        "ढूंढो",
        "ढूँढो",
        "खोजो",
        "pura",
        "poora",
        "saare",
        "sab",
        "banao",
        "dhundo",
    ];
    let w = own_words(request);
    w.len() > 25
        || request.lines().filter(|l| !l.trim().is_empty()).count() > 2
        || w.iter().any(|x| HEAVY.contains(&x.as_str()))
}

// ── Understanding the objective ──────────────────────────────────────────────

/// What the objective really asks for, settled before any planning.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Brief {
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub deliverables: Vec<String>,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub unknowns: Vec<String>,
    #[serde(default)]
    pub approach: Vec<String>,
    #[serde(default)]
    pub risks: Vec<String>,
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_owned(),
        Value::Null => String::new(),
        Value::Array(a) => a
            .iter()
            .map(as_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("; "),
        Value::Object(o) => o
            .values()
            .map(as_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(": "),
        other => other.to_string(),
    }
}

fn as_list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().map(as_text).filter(|s| !s.is_empty()).collect(),
        other => Some(as_text(other))
            .filter(|s| !s.is_empty())
            .into_iter()
            .collect(),
    }
}

impl Brief {
    /// None when the reply held no usable brief (planning goes on without one).
    pub fn read(raw: &str) -> Option<Brief> {
        let v: Value = parse_json(raw).ok()?;
        let list = |k: &str| -> Vec<String> {
            as_list(&v[k])
                .into_iter()
                .take(12)
                .map(|s| s.chars().take(400).collect())
                .collect()
        };
        let goal: String = as_text(&v["goal"]).chars().take(800).collect();
        (!goal.is_empty()).then(|| Brief {
            goal,
            deliverables: list("deliverables"),
            constraints: list("constraints"),
            unknowns: list("unknowns"),
            approach: list("approach"),
            risks: list("risks"),
        })
    }

    pub fn render(&self) -> String {
        if self.goal.is_empty() {
            return String::new();
        }
        let mut out = format!("## Understood objective\nGoal: {}\n", self.goal);
        for (label, items) in [
            ("Must deliver", &self.deliverables),
            ("Constraints", &self.constraints),
            ("Find out first", &self.unknowns),
            ("Approach", &self.approach),
            ("Watch out for", &self.risks),
        ] {
            if !items.is_empty() {
                out.push_str(&format!("{label}:\n"));
                for i in items {
                    out.push_str(&format!("- {i}\n"));
                }
            }
        }
        out
    }
}

// ── Checks run by code ───────────────────────────────────────────────────────

/// Something a program can check about a finished job, set when it is planned.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Check {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub min: u64,
}

const CHECK_KINDS: &[&str] = &[
    "file_exists",
    "file_contains",
    "file_min_bytes",
    "json_file",
    "output_contains",
    "output_min_chars",
];

#[derive(Debug, Clone, PartialEq)]
pub struct CheckResult {
    pub ok: bool,
    /// A failed hard check rejects the work outright; a soft one is a fact for the verifier.
    pub hard: bool,
    pub detail: String,
}

impl Check {
    fn valid(&self) -> bool {
        let file = self.kind.starts_with("file_") || self.kind == "json_file";
        CHECK_KINDS.contains(&self.kind.as_str())
            && (!file || !self.path.trim().is_empty())
            && (!self.kind.ends_with("_contains") || !self.text.trim().is_empty())
            && (!self.kind.contains("_min_") || self.min > 0)
    }

    pub fn is_file(&self) -> bool {
        self.kind.starts_with("file_") || self.kind == "json_file"
    }

    pub fn describe(&self) -> String {
        match self.kind.as_str() {
            "file_exists" => format!("file exists and is not empty: {}", self.path),
            "file_contains" => format!("file {} contains \"{}\"", self.path, self.text),
            "file_min_bytes" => format!("file {} is at least {} bytes", self.path, self.min),
            "json_file" => format!("file {} is valid JSON", self.path),
            "output_contains" => format!("your answer contains \"{}\"", self.text),
            _ => format!("your answer is at least {} characters", self.min),
        }
    }
}

/// Absolute path for what a plan or a model wrote; relative means the worker's folder.
pub fn resolve_path(raw: &str, workspace: &Path) -> PathBuf {
    let p = plain_path(raw);
    if p.is_absolute() {
        p
    } else {
        workspace.join(p)
    }
}

/// `C:\new\test` written in JSON with single backslashes arrives as a line break and a tab.
/// Behind a drive letter those can only have been a path: they are put back, up to the end
/// of that path. None when there is nothing to put back.
pub fn with_backslashes(s: &str) -> Option<String> {
    let letter = |c: char| match c {
        '\n' => Some('n'),
        '\t' => Some('t'),
        '\r' => Some('r'),
        '\u{8}' => Some('b'),
        '\u{c}' => Some('f'),
        _ => None,
    };
    let c: Vec<char> = s.chars().collect();
    let drive = |i: usize| {
        c.get(i).is_some_and(char::is_ascii_alphabetic)
            && c.get(i + 1) == Some(&':')
            && (i == 0 || !c[i - 1].is_alphanumeric())
    };
    let mut out = String::with_capacity(s.len() + 8);
    let (mut path, mut single, mut changed) = (false, false, false);
    for i in 0..c.len() {
        if drive(i) {
            path = true;
            // Only a path that begins with a swallowed backslash was written that way throughout.
            single = c.get(i + 2).copied().and_then(letter).is_some();
        } else if matches!(c[i], ' ' | '"' | '\'' | ';' | '|' | '<' | '>' | ',') {
            path = false;
        }
        match letter(c[i]) {
            Some(l) if path && single && !drive(i + 1) => {
                out.push('\\');
                out.push(l);
                changed = true;
            }
            _ => out.push(c[i]),
        }
    }
    changed.then_some(out)
}

/// The path a model meant: quotes, ~, %NAME%, $env:NAME, file:// and /c/… forms, "Downloads/x",
/// and the home folder of a user who does not exist on this PC.
pub fn plain_path(raw: &str) -> PathBuf {
    let mut s = raw
        .trim()
        .trim_matches(|c| matches!(c, '"' | '`' | '\''))
        .to_owned();
    if s.as_bytes().get(1) == Some(&b':') {
        // No path has a tab or a line break in it, whichever part of it was swallowed.
        let lost = [
            ('\n', "\\n"),
            ('\t', "\\t"),
            ('\r', "\\r"),
            ('\u{8}', "\\b"),
            ('\u{c}', "\\f"),
        ];
        if !s.contains(['"', ';']) && s.matches(':').count() == 1 {
            for (c, back) in lost {
                s = s.replace(c, back);
            }
        }
    }
    if let Some(rest) = s
        .strip_prefix("file:///")
        .or_else(|| s.strip_prefix("file://"))
    {
        s = urlencoding::decode(rest)
            .map(|d| d.into_owned())
            .unwrap_or_else(|_| rest.to_owned());
    }
    for (head, tail) in [("${env:", "}"), ("$env:", ""), ("$HOME", "")] {
        if let Some(rest) = s
            .get(..head.len())
            .filter(|h| h.eq_ignore_ascii_case(head))
            .map(|_| s[head.len()..].to_owned())
        {
            let cut = if tail.is_empty() {
                rest.find(['\\', '/']).unwrap_or(rest.len())
            } else {
                rest.find(tail).unwrap_or(rest.len())
            };
            let name = if head == "$HOME" {
                "USERPROFILE"
            } else {
                &rest[..cut]
            };
            let after = rest.get(cut + tail.len()..).unwrap_or("");
            s = format!("%{name}%{after}");
            break;
        }
    }
    if let Some(rest) = s.strip_prefix('~') {
        if rest.is_empty() || rest.starts_with(['/', '\\']) {
            s = format!("%USERPROFILE%{rest}");
        }
    }
    // %NAME% as Windows writes it; an unknown name is left as it is.
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(a) = rest.find('%') {
        let Some(len) = rest[a + 1..].find('%') else {
            break;
        };
        let name = &rest[a + 1..a + 1 + len];
        match std::env::var(name) {
            Ok(v) if !name.is_empty() => {
                out.push_str(&rest[..a]);
                out.push_str(&v);
            }
            _ => out.push_str(&rest[..a + len + 2]),
        }
        rest = &rest[a + len + 2..];
    }
    out.push_str(rest);
    // /c/Users/… and /mnt/c/Users/…
    let unix = out
        .strip_prefix("/mnt/")
        .or_else(|| out.strip_prefix('/'))
        .unwrap_or("");
    let mut letters = unix.chars();
    if let (true, Some(d), Some('/')) = (
        out.starts_with('/'),
        letters.next().filter(char::is_ascii_alphabetic),
        letters.next(),
    ) {
        out = format!("{}:\\{}", d.to_ascii_uppercase(), &unix[2..]);
    }
    if out.as_bytes().get(1) == Some(&b':') {
        out = out.replace('/', "\\");
    }
    known_folder(PathBuf::from(out))
}

/// Where the user's own folders are, for commands that need the real path: Desktop and
/// Documents are often inside OneDrive.
pub fn own_folders() -> String {
    let all: Vec<String> = [
        ("home", dirs::home_dir()),
        ("Desktop", dirs::desktop_dir()),
        ("Downloads", dirs::download_dir()),
        ("Documents", dirs::document_dir()),
    ]
    .into_iter()
    .filter_map(|(name, at)| Some(format!("{name} {}", at?.display())))
    .collect();
    if all.is_empty() {
        String::new()
    } else {
        format!("The user's folders: {}.\n\n", all.join("; "))
    }
}

/// "Downloads\x" and "C:\Users\<someone else>\Desktop\x" mean this user's own folders.
fn known_folder(p: PathBuf) -> PathBuf {
    let own = |name: &str| match name.to_lowercase().as_str() {
        "desktop" => dirs::desktop_dir(),
        "documents" | "my documents" => dirs::document_dir(),
        "downloads" => dirs::download_dir(),
        "pictures" => dirs::picture_dir(),
        "videos" => dirs::video_dir(),
        "music" => dirs::audio_dir(),
        _ => None,
    };
    let parts: Vec<String> = p
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if !p.is_absolute() {
        if let Some(dir) = parts.first().filter(|_| !p.has_root()).and_then(|n| own(n)) {
            return parts[1..].iter().fold(dir, |d, x| d.join(x));
        }
        return p;
    }
    // [ "C:", "\\", "Users", name, … ]
    let Some(home) = dirs::home_dir() else {
        return p;
    };
    if parts.len() < 4
        || !parts[2].eq_ignore_ascii_case("users")
        || matches!(
            parts[3].to_lowercase().as_str(),
            "public" | "default" | "all users"
        )
    {
        return p;
    }
    let root: PathBuf = [&parts[0], &parts[1], &parts[2], &parts[3]]
        .iter()
        .collect();
    let mine = root
        .to_string_lossy()
        .eq_ignore_ascii_case(&home.to_string_lossy());
    if !mine && (root.exists() || root.parent() != home.parent()) {
        return p;
    }
    let rest = &parts[4..];
    // Desktop and Documents may live elsewhere (OneDrive).
    if let Some(dir) = rest
        .first()
        .and_then(|n| own(n))
        .filter(|d| d.exists() && !home.join(&rest[0]).exists())
    {
        return rest[1..].iter().fold(dir, |d, x| d.join(x));
    }
    if mine {
        return p;
    }
    rest.iter().fold(home, |d, x| d.join(x))
}

pub fn run_checks(checks: &[Check], workspace: &Path, output: &str) -> Vec<CheckResult> {
    const MAX_READ: u64 = 20_000_000;
    checks
        .iter()
        .filter(|c| c.valid())
        .map(|c| {
            let hard = c.is_file();
            let path = resolve_path(&c.path, workspace);
            let size = std::fs::metadata(&path)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len());
            let read = || match size {
                Some(n) if n <= MAX_READ => std::fs::read(&path).ok(),
                _ => None,
            };
            let ok = match c.kind.as_str() {
                "file_exists" => size.is_some_and(|n| n > 0),
                "file_min_bytes" => size.is_some_and(|n| n >= c.min),
                "file_contains" => read().is_some_and(|b| {
                    String::from_utf8_lossy(&b)
                        .to_lowercase()
                        .contains(&c.text.to_lowercase())
                }),
                "json_file" => read().is_some_and(|b| serde_json::from_slice::<Value>(&b).is_ok()),
                "output_contains" => output.to_lowercase().contains(&c.text.to_lowercase()),
                _ => output.trim().chars().count() as u64 >= c.min,
            };
            CheckResult {
                ok,
                hard,
                detail: c.describe(),
            }
        })
        .collect()
}

// ── Plans: repair what is sloppy, point out what is weak ─────────────────────

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').chars().take(28).collect()
}

fn first_text(o: &Map<String, Value>, keys: &[&str]) -> String {
    keys.iter()
        .map(|k| o.get(*k).map(as_text).unwrap_or_default())
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn number(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => match s.trim().to_lowercase().as_str() {
            "critical" | "urgent" | "highest" => 3,
            "high" => 2,
            "medium" | "normal" => 1,
            other => other.replace([',', '_'], "").parse().unwrap_or(0),
        },
        _ => 0,
    }
}

/// Text that cannot be done with read-only tools (no browser control, commands or writes).
fn needs_actions(text: &str) -> bool {
    const ACTS: &[&str] = &[
        "browser",
        "click",
        "navigate",
        "install",
        "execute",
        "shell",
        "command",
        "powershell",
        "script",
        "scan",
        "download",
        "register",
        "submit",
        "fill",
        "upload",
        "send",
        "post",
        "save",
        "write",
        "edit",
        "launch",
        "screenshot",
        "login",
        "login,",
        "nmap",
        "nuclei",
        "python",
        "compile",
        "deploy",
        "sign",
        "run",
    ];
    words(text).iter().any(|w| ACTS.contains(&w.as_str()))
}

/// Work on an account needs the browser the user is signed in to.
fn needs_sign_in(text: &str) -> bool {
    let l = text.to_lowercase();
    [
        "log in",
        "login",
        "logged in",
        "logged-in",
        "sign in",
        "signed in",
        "signed-in",
        "sign-in",
        "my account",
        "user's account",
        "users account",
        "dashboard",
        "inbox",
        "my profile",
        "user's profile",
        "लॉगिन",
        "लॉग इन",
        "अकाउंट",
        "साइन इन",
    ]
    .iter()
    .any(|k| l.contains(k))
}

/// Turn whatever the planner returned into a well-formed plan: field names and
/// types, ids, tool access, criteria, unknown or circular dependencies, duplicate
/// jobs. Meaning is never invented; every change is reported.
/// `external` are ids outside this plan that jobs may depend on.
pub fn repair_plan(
    plan: Value,
    external: &HashSet<String>,
    effectful: &dyn Fn(&str) -> bool,
) -> Result<(Value, Vec<String>)> {
    let mut notes = Vec::new();
    let mut root = match plan {
        Value::Object(o) => o,
        Value::Array(a) => Map::from_iter([("jobs".to_owned(), Value::Array(a))]),
        _ => bail!("the plan is not a JSON object"),
    };
    if !root.contains_key("jobs") {
        if let Some(Value::Object(inner)) = root.get("plan").cloned() {
            root = inner;
        }
        for k in ["tasks", "subtasks", "steps", "plan"] {
            if !root.contains_key("jobs") && root.get(k).is_some_and(Value::is_array) {
                let v = root.remove(k).unwrap_or_default();
                root.insert("jobs".into(), v);
            }
        }
    }
    let Some(Value::Array(raw_jobs)) = root.remove("jobs") else {
        bail!("missing field `jobs`")
    };

    let mut ids: HashMap<String, String> = HashMap::new(); // as written -> final
    let mut used: HashSet<String> = external.clone();
    let mut seen_tasks: HashMap<String, String> = HashMap::new();
    let mut jobs: Vec<Map<String, Value>> = Vec::new();
    for (i, raw) in raw_jobs.into_iter().enumerate() {
        let o = match raw {
            Value::Object(o) => o,
            Value::String(s) => Map::from_iter([("task".to_owned(), Value::String(s))]),
            _ => continue,
        };
        let task = first_text(
            &o,
            &[
                "task",
                "description",
                "objective",
                "goal",
                "instruction",
                "instructions",
                "prompt",
            ],
        );
        let written = first_text(&o, &["id", "job_id", "name", "title"]);
        if task.is_empty() {
            notes.push(format!("dropped job {} without a task", i + 1));
            continue;
        }
        let key = words(&task).join(" ");
        if let Some(same) = seen_tasks.get(&key) {
            notes.push(format!("merged duplicate job `{written}` into `{same}`"));
            ids.insert(written, same.clone());
            continue;
        }
        let base = Some(slug(&written))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("job_{}", i + 1));
        let mut id = base.clone();
        let mut n = 2;
        while !used.insert(id.clone()) {
            id = format!("{base}_{n}");
            n += 1;
        }
        ids.insert(written, id.clone());
        ids.insert(id.clone(), id.clone());
        ids.insert(format!("{}", i + 1), id.clone()); // "depends on 1"
        seen_tasks.insert(key, id.clone());

        let expected = first_text(&o, &["expected_output", "output", "deliverable"]);
        let mut required = o.get("required_tools").map(as_list).unwrap_or_default();
        let mut tools = match o.get("tools") {
            Some(Value::Array(a)) => {
                required.extend(a.iter().map(as_text).filter(|s| !s.is_empty()));
                "read".to_owned()
            }
            Some(Value::String(s)) => match s.trim().to_lowercase().as_str() {
                "all" | "any" | "*" | "full" | "write" | "read_write" | "readwrite" => "all".into(),
                "none" | "no" => "none".into(),
                "" | "read" | "read_only" | "readonly" | "read-only" => "read".into(),
                other => {
                    required.push(other.to_owned());
                    "read".to_owned()
                }
            },
            _ => "read".into(),
        };
        let checks: Vec<Check> = match o.get("checks") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|c| {
                    let m = c.as_object()?;
                    let c = Check {
                        kind: first_text(m, &["kind", "type"]).to_lowercase(),
                        path: first_text(m, &["path", "file"]),
                        text: first_text(m, &["text", "value", "contains"]),
                        min: number(
                            m.get("min")
                                .or_else(|| m.get("min_bytes"))
                                .or_else(|| m.get("min_chars")),
                        )
                        .max(0) as u64,
                    };
                    c.valid().then_some(c)
                })
                .take(12)
                .collect(),
            _ => Vec::new(),
        };
        let about = format!("{task} {expected}");
        let session = first_text(&o, &["session"]).to_lowercase();
        let signed_in = session == "signed_in" || needs_sign_in(&about);
        if tools != "all"
            && (signed_in
                || needs_actions(&about)
                || checks.iter().any(Check::is_file)
                || required.iter().any(|t| effectful(t)))
        {
            notes.push(format!(
                "`{id}` needs to act, so it gets all tools instead of {tools}"
            ));
            tools = "all".into();
        }
        if tools == "none" && !required.is_empty() {
            tools = "read".into();
        }
        let mut criteria = [
            "completion_criteria",
            "criteria",
            "done_when",
            "acceptance_criteria",
        ]
        .iter()
        .map(|k| o.get(*k).map(as_list).unwrap_or_default())
        .find(|l| !l.is_empty())
        .unwrap_or_default();
        criteria.truncate(32);
        if criteria.is_empty() {
            criteria.push(if expected.is_empty() {
                format!(
                    "Fully done, with observed evidence: {}",
                    task.chars().take(300).collect::<String>()
                )
            } else {
                format!(
                    "Delivered in full: {}",
                    expected.chars().take(300).collect::<String>()
                )
            });
            notes.push(format!(
                "`{id}` had no completion criteria; using its expected result"
            ));
        }
        let capability = first_text(&o, &["capability"]).to_lowercase();
        let capability = match capability.as_str() {
            "general" | "research" | "coding" | "reasoning" | "fast" | "vision"
            | "security_local" => capability,
            "code" | "software" | "programming" => "coding".into(),
            "web" | "search" | "browsing" => "research".into(),
            "analysis" | "planning" => "reasoning".into(),
            _ => "general".into(),
        };
        let modes: Map<String, Value> = match o.get("resource_modes") {
            Some(Value::Object(m)) => m
                .iter()
                .filter(|(_, v)| matches!(v.as_str(), Some("shared" | "exclusive")))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            _ => Map::new(),
        };
        let mut resources = o.get("resources").map(as_list).unwrap_or_default();
        resources.truncate(64);
        let deps = ["deps", "depends_on", "dependencies", "after"]
            .iter()
            .find_map(|k| o.get(*k).filter(|v| !v.is_null()))
            .map(|v| match v {
                Value::String(s) => s
                    .split(',')
                    .map(|d| d.trim().to_owned())
                    .filter(|d| !d.is_empty())
                    .collect(),
                other => as_list(other),
            })
            .unwrap_or_default();
        let role = Some(first_text(&o, &["role", "agent", "specialist"]))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "specialist".into());
        let manager = o
            .get("manager")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        jobs.push(Map::from_iter([
            ("id".to_owned(), json!(id)),
            ("role".to_owned(), json!(role)),
            ("task".to_owned(), json!(task)),
            ("deps".to_owned(), json!(deps)),
            ("resources".to_owned(), json!(resources)),
            ("resource_modes".to_owned(), Value::Object(modes)),
            ("capability".to_owned(), json!(capability)),
            ("tools".to_owned(), json!(tools)),
            (
                "priority".to_owned(),
                json!(number(o.get("priority")).clamp(-100, 100)),
            ),
            ("completion_criteria".to_owned(), json!(criteria)),
            ("manager".to_owned(), json!(manager)),
            ("expected_output".to_owned(), json!(expected)),
            ("required_tools".to_owned(), json!(required)),
            (
                "estimated_tokens".to_owned(),
                json!(number(o.get("estimated_tokens")).max(0)),
            ),
            ("checks".to_owned(), json!(checks)),
            (
                "session".to_owned(),
                json!(if signed_in { "signed_in" } else { "" }),
            ),
        ]));
    }
    if jobs.is_empty() {
        bail!("the plan has no usable jobs");
    }

    // Dependencies: final ids only, no unknowns, no self, no repeats.
    let mut dep_lists: Vec<Vec<String>> = Vec::new();
    for j in &jobs {
        let id = as_text(&j["id"]);
        let mut list: Vec<String> = Vec::new();
        for d in as_list(&j["deps"]) {
            let found = ids
                .get(&d)
                .or_else(|| ids.get(&slug(&d)))
                .cloned()
                .or_else(|| external.contains(&d).then(|| d.clone()));
            match found {
                Some(d) if d == id || list.contains(&d) => {}
                Some(d) => list.push(d),
                None => notes.push(format!("`{id}` depended on unknown `{d}`; ignored")),
            }
        }
        dep_lists.push(list);
    }
    // Break cycles at the job written first: planners list work in order.
    let all: Vec<String> = jobs.iter().map(|j| as_text(&j["id"])).collect();
    loop {
        let mut done: HashSet<&str> = external.iter().map(String::as_str).collect();
        loop {
            let before = done.len();
            for (id, deps) in all.iter().zip(&dep_lists) {
                if deps.iter().all(|d| done.contains(d.as_str())) {
                    done.insert(id);
                }
            }
            if done.len() == before {
                break;
            }
        }
        let Some(stuck) = all.iter().position(|id| !done.contains(id.as_str())) else {
            break;
        };
        let keep: HashSet<String> = done.iter().map(|s| (*s).to_owned()).collect();
        notes.push(format!(
            "`{}` was in a dependency cycle; it now runs first",
            all[stuck]
        ));
        dep_lists[stuck].retain(|d| keep.contains(d));
    }
    for (j, deps) in jobs.iter_mut().zip(dep_lists) {
        j.insert("deps".into(), json!(deps));
    }

    // Managers: keep well-formed ones; an unknown or circular parent becomes none.
    let mut managers: Vec<Map<String, Value>> = Vec::new();
    let mut mids: HashSet<String> = HashSet::new();
    if let Some(Value::Array(a)) = root.remove("managers") {
        for m in a.iter().filter_map(Value::as_object) {
            let id = first_text(m, &["id", "name"]);
            if id.is_empty() || id.len() > 128 || !mids.insert(id.clone()) || managers.len() >= 24 {
                continue;
            }
            managers.push(Map::from_iter([
                ("id".to_owned(), json!(id)),
                ("role".to_owned(), json!(first_text(m, &["role"]))),
                (
                    "parent_manager".to_owned(),
                    json!(Some(first_text(m, &["parent_manager", "parent"]))
                        .filter(|s| !s.is_empty())),
                ),
                (
                    "objective".to_owned(),
                    json!(first_text(m, &["objective", "task"])),
                ),
                (
                    "completion_criteria".to_owned(),
                    json!(m
                        .get("completion_criteria")
                        .map(as_list)
                        .unwrap_or_default()),
                ),
            ]));
        }
    }
    let parents: HashMap<String, String> = managers
        .iter()
        .map(|m| (as_text(&m["id"]), as_text(&m["parent_manager"])))
        .collect();
    for m in &mut managers {
        let (mut cur, mut hops) = (as_text(&m["parent_manager"]), 0);
        while !cur.is_empty() && hops <= 4 {
            match parents.get(&cur) {
                Some(p) => cur = p.clone(),
                None => hops = 99,
            }
            hops += 1;
        }
        if hops > 4 {
            m.insert("parent_manager".into(), Value::Null);
        }
    }

    let mut out = Map::new();
    out.insert("jobs".into(), json!(jobs));
    out.insert("managers".into(), json!(managers));
    if let Some(Value::Object(a)) = root.remove("analysis") {
        out.insert(
            "analysis".into(),
            json!({
                "complexity": first_text(&a, &["complexity"]).to_lowercase(),
                "domain": first_text(&a, &["domain"]),
                "deliverables": a.get("deliverables").map(as_list).unwrap_or_default(),
                "constraints": a.get("constraints").map(as_list).unwrap_or_default(),
            }),
        );
    }
    Ok((Value::Object(out), notes))
}

/// Weak spots in a valid plan, in words the planner can act on.
pub fn lint_plan(plan: &Value) -> Vec<String> {
    const VAGUE: &[&str] = &[
        "done",
        "complete",
        "completed",
        "works",
        "good",
        "correct",
        "success",
        "successful",
        "finished",
        "task",
        "is",
        "it",
        "the",
        "all",
        "as",
        "expected",
        "properly",
        "fully",
        "well",
        "job",
        "be",
        "must",
    ];
    let mut out = Vec::new();
    let empty = Vec::new();
    let jobs = plan["jobs"].as_array().unwrap_or(&empty);
    for j in jobs {
        let id = as_text(&j["id"]);
        if words(&as_text(&j["task"])).len() < 4 {
            out.push(format!(
                "`{id}`: the task is too short; say what to do, on what, and what to produce"
            ));
        }
        let vague = as_list(&j["completion_criteria"])
            .iter()
            .all(|c| words(c).iter().all(|w| VAGUE.contains(&w.as_str())));
        if vague {
            out.push(format!(
                "`{id}`: completion criteria cannot be checked; name something observable"
            ));
        }
        if as_text(&j["expected_output"]).is_empty() {
            out.push(format!("`{id}`: no expected_output"));
        }
    }
    let independent = jobs
        .iter()
        .filter(|j| as_list(&j["deps"]).is_empty())
        .count();
    if jobs.len() >= 4 && independent == jobs.len() {
        out.push(
            "no job depends on another; if a job uses another's result, add it to deps".into(),
        );
    }
    if jobs.len() >= 4
        && jobs.iter().skip(1).all(|j| as_list(&j["deps"]).len() == 1)
        && independent == 1
    {
        out.push(
            "everything runs one after another; let unrelated jobs run at the same time".into(),
        );
    }
    out
}

// ── The worker's method ──────────────────────────────────────────────────────

/// How a worker is told to work. Short on purpose: small models follow few rules well.
pub fn worker_method(can_act: bool, signed_in_browser: bool) -> String {
    let mut s = String::from(
        "## How to work\n\
         1. Read the task, the criteria and the checks. Say in one line what finished looks like.\n\
         2. List the few steps you will take, then do them one at a time.\n\
         3. After every tool call, read the result before choosing the next step. Base each step on what you saw, not on what you expected.\n\
         4. When a call fails, read the error and change something. Never send the same call twice; after two failures use a different tool or route.\n\
         5. Never guess a URL, id, file name, window title or page ref. Find it first: search, list, or follow a link you can see.\n\
         6. Facts come from tool results or the inputs given to you. If you could not confirm something, say so.\n\
         7. Do only this job. Other agents do the rest.\n\
         8. You have about 25 tool calls. After 18, stop exploring and finish with what you have; a partial result with its evidence is worth more than none.\n",
    );
    if can_act {
        s.push_str(
            "- Commands run in Windows PowerShell 5.1: join with `;` (no `&&` or `||`), quote paths that have spaces, and use full paths to programs.\n\
             - Page refs (e12) expire after every click or navigation: take a new browser_snapshot first.\n\
             - Before repeating anything that changes the outside world, look whether it already happened.\n\
             - To see the user's screen, call see_screen yourself, only when the job needs it. Never ask anyone to describe it.\n\
             - Stay inside what the user allowed. For anything they did not allow, stop as WAITING_FOR_USER with KIND: permission.\n",
        );
        s.push_str(if signed_in_browser {
            "- You are using Ghost's own browser window, which keeps the user's sign-ins; it is yours alone for now. Do not sign out or change account settings. \
             If a site you need is not signed in, leave its sign-in page open there and stop as WAITING_FOR_USER with KIND: sign_in, saying in NEED which site to sign in to in Ghost's browser window.\n"
        } else {
            "- Your browser is private to you and signed in nowhere.\n"
        });
    }
    s.push_str(
        "\n## Finish with exactly this\n\
         RESULT: the deliverable itself, complete, not a description of it\n\
         EVIDENCE: for each criterion, what you observed that shows it is met\n\
         FILES: full path of every file you made, or none\n\
         NOT DONE: anything missing or unconfirmed, or none\n\
         If only the user can unblock you, answer with these three lines instead (the words before the colons exactly as here; write NEED in the user's language):\n\
         WAITING_FOR_USER\n\
         KIND: sign_in, code, captcha, password, payment, permission or information\n\
         NEED: what exactly you need from them\n",
    );
    s
}

/// A worker that cannot go on without the user. `kind` is None when it said so
/// without naming one of the kinds, whatever language it used.
#[derive(Debug, Clone, PartialEq)]
pub struct Waiting {
    pub kind: Option<&'static str>,
    pub ask: String,
}

fn waiting_kind(s: &str) -> Option<&'static str> {
    let k: String = s
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    Some(match k.trim_matches('_') {
        "sign_in" | "signin" | "login" | "log_in" => "sign_in",
        "code" | "otp" | "one_time_code" | "2fa" => "code",
        "captcha" => "captcha",
        "password" | "credentials" | "api_key" => "password",
        "payment" | "pay" => "payment",
        "permission" | "approval" => "permission",
        "information" | "info" | "question" | "choice" => "information",
        _ => return None,
    })
}

/// Read from the status line and the KIND field, never from the wording of the
/// request, so it works in any language.
pub fn waiting(output: &str) -> Option<Waiting> {
    let t = output.trim();
    if t.starts_with('{') || t.starts_with("```") {
        if let Ok(v) = parse_json::<Value>(t) {
            if waiting_status(&as_text(&v["status"])) {
                return Some(Waiting {
                    kind: waiting_kind(&as_text(&v["kind"])),
                    ask: ask_text(&as_text(&v["need"])),
                });
            }
        }
    }
    let bare = |l: &str| {
        l.trim()
            .trim_start_matches(|c| matches!(c, '*' | '#' | '`' | '-' | '>' | ' '))
            .trim_end_matches(['*', '`', ' '])
            .to_owned()
    };
    let lines: Vec<String> = t.lines().map(bare).collect();
    let field = |l: &str, name: &str| -> Option<String> {
        let (a, b) = l.split_once([':', '：'])?;
        a.trim_matches(['*', ' '])
            .eq_ignore_ascii_case(name)
            .then(|| b.trim_matches(['*', '`', ' ']).to_owned())
    };
    if let Some(at) = lines.iter().position(|l| waiting_status(l)) {
        let (mut kind, mut need, mut in_need) = (None, Vec::new(), false);
        for l in &lines[at + 1..] {
            if let Some(k) = field(l, "KIND") {
                kind = waiting_kind(&k);
                in_need = false;
            } else if let Some(n) = field(l, "NEED") {
                need.push(n);
                in_need = true;
            } else if in_need || (need.is_empty() && kind.is_none()) {
                need.push(l.clone());
            }
        }
        return Some(Waiting {
            kind,
            ask: ask_text(&need.join(" ")),
        });
    }
    let first = lines.iter().position(|l| !l.is_empty())?;
    let ask = field(&lines[first], "BLOCKED")?;
    let kind = lines[first + 1..]
        .iter()
        .find_map(|l| field(l, "KIND"))
        .and_then(|k| waiting_kind(&k));
    Some(Waiting {
        kind,
        ask: ask_text(&ask),
    })
}

fn waiting_status(line: &str) -> bool {
    let flat: String = line
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    matches!(flat.as_str(), "waitingforuser" | "statuswaitingforuser")
}

fn ask_text(s: &str) -> String {
    let s: String = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(600)
        .collect();
    if s.is_empty() {
        "the worker did not say what it needs".into()
    } else {
        s
    }
}

/// The deliverable itself out of a worker's report, with what it left undone.
pub fn result_section(output: &str) -> String {
    let heading = |line: &str| -> Option<(usize, String)> {
        let t = line.trim_start_matches(|c| matches!(c, '*' | '#' | ' '));
        ["RESULT", "EVIDENCE", "FILES", "NOT DONE"]
            .iter()
            .position(|h| {
                let Some(rest) = t.get(h.len()..) else {
                    return false;
                };
                t[..h.len()].eq_ignore_ascii_case(h)
                    && rest.trim_start_matches('*').starts_with(':')
            })
            .map(|i| {
                (
                    i,
                    t.split_once(':')
                        .map(|(_, r)| r.trim_start_matches('*').trim().to_owned())
                        .unwrap_or_default(),
                )
            })
    };
    let mut parts: [Vec<String>; 4] = Default::default();
    let mut at = None;
    for line in output.lines() {
        match heading(line) {
            Some((i, rest)) => {
                at = Some(i);
                if !rest.is_empty() {
                    parts[i].push(rest);
                }
            }
            None => {
                if let Some(i) = at {
                    parts[i].push(line.to_owned());
                }
            }
        }
    }
    let result = parts[0].join("\n").trim().to_owned();
    if result.is_empty() {
        return output.trim().to_owned();
    }
    let left = parts[3].join("\n").trim().to_owned();
    let nothing = matches!(
        left.trim_end_matches('.').to_lowercase().as_str(),
        "" | "none" | "nothing" | "n/a" | "-"
    );
    if nothing {
        result
    } else {
        format!("{result}\n\nNot done: {left}")
    }
}

/// A short answer that only says what will be done. Nothing follows it: the run has ended.
pub fn announces_only(answer: &str) -> bool {
    let l = answer.trim().to_lowercase().replace('’', "'");
    let reports = l.contains("result:") || l.contains("not done:");
    l.chars().count() < 400
        && !reports
        && [
            "i will ",
            "i'll ",
            "let me ",
            "i am going to ",
            "i'm going to ",
            "next, i ",
            "now i will ",
            "now i'll ",
            "first, i ",
            "मैं अब ",
            "अब मैं ",
            "main ab ",
            "ab main ",
        ]
        .iter()
        .any(|k| l.starts_with(k))
}

/// What to say when a worker stops before the work is finished; None when it may stop.
pub fn unfinished(answer: &str, last_call_failed: bool, has_tools: bool) -> Option<&'static str> {
    match waiting(answer) {
        Some(Waiting { kind: Some(_), .. }) => return None,
        Some(_) => {
            return Some("If only the user can unblock this, say it in exactly this form: a line WAITING_FOR_USER, a line KIND: (sign_in, code, captcha, password, payment, permission or information), a line NEED: what you need. Otherwise carry on another way.")
        }
        None => {}
    }
    if !has_tools {
        return None;
    }
    let l = answer.trim().to_lowercase().replace('’', "'");
    let short = l.chars().count() < 400;
    let reports = l.contains("result:") || l.contains("not done:");
    if announces_only(answer) {
        return Some("You said what you will do but did not do it. Do it now with tool calls, then give the finished result.");
    }
    let asks = [
        "should i ",
        "would you like",
        "do you want me",
        "shall i ",
        "can i proceed",
        "क्या मैं ",
        "kya main ",
    ]
    .iter()
    .any(|k| l.contains(k));
    if short && !reports && asks && l.ends_with('?') {
        return Some("Nobody can answer questions during this job. Choose the sensible option yourself, carry on, and note the choice in your result.");
    }
    let admits = [
        "fail",
        "error",
        "could not",
        "couldn't",
        "unable",
        "not done",
        "did not",
        "didn't",
        "not available",
        "denied",
        "blocked",
        "नहीं",
        "nahi",
    ]
    .iter()
    .any(|k| l.contains(k));
    // A filled-in NOT DONE admits it in any language.
    let left = result_section(answer).contains("\n\nNot done: ");
    if last_call_failed && !admits && !left {
        return Some("Your last tool call failed and your answer does not mention it. Fix it another way, or state plainly under NOT DONE what is missing.");
    }
    None
}

/// The way out of a failed tool call, for errors that keep coming back.
pub fn coach(tool: &str, error: &str) -> Option<&'static str> {
    let e = error.to_lowercase();
    let has = |k: &str| e.contains(k);
    if has("not a valid statement separator") {
        return Some("This is Windows PowerShell 5.1: separate commands with `;`, or use `if ($?) { … }` instead of `&&`.");
    }
    if has("latest snapshot") {
        return Some("Refs expire when the page changes. Call browser_snapshot and use a ref from that new list.");
    }
    if has("nothing on the page matches") || has("nothing visible on page") {
        return Some("It is not on this page as written. Take a browser_snapshot and use what is really there; scroll or go back if it is elsewhere.");
    }
    if has("no matching window") {
        return Some("Titles change. Call list_windows and use a short part of a title it shows, such as the app name.");
    }
    if has("is not recognized as the name") || has("is not recognized as an internal") {
        return Some("Not on PATH. Find it with `Get-Command name` or `where.exe name`, or look in its install folder and call it by full path. Install it only if it is really missing; a fresh install needs the full path.");
    }
    if has("invalid arguments for") || has("unknown key") || has("unknown field") {
        return Some("Nothing ran. Re-read this tool's parameters and send only those, with the right types.");
    }
    if has("execution of scripts is disabled") {
        return Some("Run it with `powershell -NoProfile -ExecutionPolicy Bypass -File <path>`.");
    }
    if has("404")
        && (tool.contains("fetch")
            || tool.contains("browser")
            || tool.contains("web")
            || tool.contains("api"))
    {
        return Some("That address does not exist. Do not try variations: open the site's home or search page and follow a real link, or use web_search.");
    }
    if has("missing opening '('")
        || has("the token '&&'")
        || has("the token '||'")
        || has("cannot be found that matches parameter name 'la'")
    {
        return Some("That is bash. This is Windows PowerShell 5.1: foreach ($x in 'a','b') { … }, `;` between commands, Get-ChildItem -Force.");
    }
    if has("403") && (tool.contains("fetch") || tool.contains("api")) {
        return Some("That site refuses to be fetched. Open it with browser_navigate if you have the browser; otherwise take the facts from another source.");
    }
    if has("429") || has("rate limit") || has("too many requests") {
        return Some("Rate limited. Use another source, or do other steps before coming back.");
    }
    if has("timed out") || has("timeout") || has("deadline has elapsed") {
        return Some("It took too long. Split it into smaller pieces, or raise the tool's timeout if it has one.");
    }
    if has("access is denied") || has("permission denied") || has("being used by another process") {
        return Some("Check the path and whether another program holds it; write to your own workspace folder instead.");
    }
    if has("cannot find path")
        || has("no such file")
        || has("could not find file")
        || has("cannot find the path")
    {
        return Some("List the parent folder to see the real names before trying again.");
    }
    None
}

// ── Judging the judge, and the final answer ──────────────────────────────────

/// Evidence that says nothing ("looks good") is no evidence.
pub fn real_evidence(items: &[String]) -> Vec<String> {
    const EMPTY: &[&str] = &[
        "ok",
        "done",
        "good",
        "looks",
        "correct",
        "verified",
        "passed",
        "pass",
        "yes",
        "task",
        "completed",
        "complete",
        "worker",
        "the",
        "output",
        "is",
        "was",
        "result",
        "says",
        "said",
        "it",
        "all",
        "criteria",
        "met",
        "fine",
        "seems",
        "as",
        "expected",
        "successfully",
        "success",
        "and",
        "to",
        "be",
    ];
    items
        .iter()
        .filter(|s| {
            let w = words(s);
            !w.is_empty() && !w.iter().all(|x| EMPTY.contains(&x.as_str()))
        })
        .cloned()
        .collect()
}

/// What is measured: the number, its unit, and the words it counts.
#[derive(Debug, Default, Clone)]
struct Quantity {
    value: String,
    unit: Option<&'static str>,
    words: Vec<String>,
}

const UNITS: &[(&str, &str)] = &[
    ("ms", "ms"),
    ("sec", "s"),
    ("secs", "s"),
    ("second", "s"),
    ("seconds", "s"),
    ("सेकंड", "s"),
    ("min", "min"),
    ("mins", "min"),
    ("minute", "min"),
    ("minutes", "min"),
    ("मिनट", "min"),
    ("hr", "h"),
    ("hrs", "h"),
    ("hour", "h"),
    ("hours", "h"),
    ("घंटे", "h"),
    ("घंटा", "h"),
    ("ghante", "h"),
    ("day", "d"),
    ("days", "d"),
    ("दिन", "d"),
    ("din", "d"),
    ("kb", "kb"),
    ("mb", "mb"),
    ("gb", "gb"),
    ("tb", "tb"),
    ("%", "%"),
    ("percent", "%"),
    ("प्रतिशत", "%"),
    ("$", "usd"),
    ("usd", "usd"),
    ("dollar", "usd"),
    ("dollars", "usd"),
    ("डॉलर", "usd"),
    ("₹", "inr"),
    ("rs", "inr"),
    ("inr", "inr"),
    ("rupee", "inr"),
    ("rupees", "inr"),
    ("रुपये", "inr"),
    ("रुपए", "inr"),
    ("रुपया", "inr"),
    ("€", "eur"),
    ("eur", "eur"),
    ("euro", "eur"),
    ("euros", "eur"),
    ("px", "px"),
    ("km", "km"),
    ("kg", "kg"),
];

/// "one"/"एक" and "दो" (also "give") are left out: they are rarely counts.
const NUMBER_WORDS: &[(&str, &str)] = &[
    ("two", "2"),
    ("three", "3"),
    ("four", "4"),
    ("five", "5"),
    ("six", "6"),
    ("seven", "7"),
    ("eight", "8"),
    ("nine", "9"),
    ("ten", "10"),
    ("eleven", "11"),
    ("twelve", "12"),
    ("तीन", "3"),
    ("चार", "4"),
    ("पाँच", "5"),
    ("पांच", "5"),
    ("छह", "6"),
    ("सात", "7"),
    ("आठ", "8"),
    ("नौ", "9"),
    ("दस", "10"),
];

const GLUE: &[&str] = &[
    "the",
    "a",
    "an",
    "of",
    "in",
    "on",
    "at",
    "to",
    "for",
    "with",
    "from",
    "by",
    "is",
    "are",
    "was",
    "were",
    "out",
    "more",
    "than",
    "about",
    "only",
    "total",
    "all",
    "that",
    "this",
    "which",
    "as",
    "per",
    "में",
    "से",
    "के",
    "का",
    "की",
    "को",
    "है",
    "हैं",
    "थे",
    "था",
    "ने",
    "पर",
    "ही",
    "भी",
    "कुल",
    "me",
    "mein",
    "se",
    "ke",
    "ka",
    "ki",
    "ko",
    "hai",
    "hain",
    "the",
    "tha",
];

const BREAKS: &[&str] = &[
    "and",
    "but",
    "while",
    "whereas",
    "और",
    "तथा",
    "लेकिन",
    "जबकि",
    "aur",
    "lekin",
    "jabki",
];

enum Tok {
    Num(String, Option<&'static str>),
    Word(String),
    Break,
}

fn unit_of(w: &str) -> Option<&'static str> {
    UNITS.iter().find(|(k, _)| *k == w).map(|(_, u)| *u)
}

fn plain_number(s: &str) -> String {
    let s = s.replace(',', "");
    let s = match s.split_once('.') {
        Some(_) => s.trim_end_matches('0').trim_end_matches('.').to_owned(),
        None => s,
    };
    let t = s.trim_start_matches('0');
    if t.is_empty() || t.starts_with('.') {
        format!("0{t}")
    } else {
        t.to_owned()
    }
}

fn tokens(line: &str) -> Vec<Tok> {
    let c: Vec<char> = line
        .chars()
        .map(|c| match c as u32 {
            d @ 0x0966..=0x096F => char::from(b'0' + (d - 0x0966) as u8),
            _ => c,
        })
        .collect();
    let word_char = |c: char| {
        c.is_alphanumeric() || c == '_' || ('\u{0900}'..='\u{097F}').contains(&c) && c != '।'
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if c[i].is_ascii_digit() {
            let start = i;
            while i < c.len() {
                let digits_after = c[i + 1..].iter().take_while(|d| d.is_ascii_digit()).count();
                match c[i] {
                    d if d.is_ascii_digit() => i += 1,
                    '.' if digits_after > 0 => i += 1,
                    ',' if (2..=3).contains(&digits_after) => i += 1,
                    _ => break,
                }
            }
            let value: String = c[start..i].iter().collect();
            let before = c[..start]
                .iter()
                .rev()
                .find(|x| !x.is_whitespace())
                .map(|x| x.to_string())
                .unwrap_or_default();
            let mut unit = unit_of(&before).filter(|_| matches!(before.as_str(), "$" | "₹" | "€"));
            let s = i;
            while i < c.len() && c[i].is_alphabetic() {
                i += 1;
            }
            let suffix: String = c[s..i].iter().collect::<String>().to_lowercase();
            unit = unit.or_else(|| unit_of(&suffix));
            out.push(Tok::Num(plain_number(&value), unit));
        } else if word_char(c[i]) {
            let start = i;
            // "gpt-5" is one name, not a count.
            while i < c.len()
                && (word_char(c[i])
                    || (c[i] == '-' && c.get(i + 1).is_some_and(char::is_ascii_digit)))
            {
                i += 1;
            }
            let w: String = c[start..i].iter().collect::<String>().to_lowercase();
            if BREAKS.contains(&w.as_str()) {
                out.push(Tok::Break);
            } else if let Some((_, n)) = NUMBER_WORDS.iter().find(|(k, _)| *k == w) {
                out.push(Tok::Num((*n).to_owned(), None));
            } else {
                out.push(Tok::Word(w));
            }
        } else {
            match c[i] {
                '%' => out.push(Tok::Word("%".into())),
                ',' | ';' | '|' | '(' | ')' | '[' | ']' | '।' | '!' | '?' | '—' | '–' => {
                    out.push(Tok::Break)
                }
                '.' if c.get(i + 1).is_none_or(|n| n.is_whitespace()) => out.push(Tok::Break),
                _ => {}
            }
            i += 1;
        }
    }
    out
}

/// Links, addresses, paths and file names are compared whole, not as numbers.
fn without_names(line: &str) -> String {
    line.split_inclusive(char::is_whitespace)
        .filter(|t| !is_name(&trim_token(t)))
        .collect()
}

fn trim_token(t: &str) -> String {
    t.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '`'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '<'
                    | '>'
                    | '*'
                    | ','
                    | ';'
                    | ':'
                    | '।'
                    | '.'
                    | '!'
                    | '?'
                    | '“'
                    | '”'
            )
    })
    .to_owned()
}

const FILE_ENDINGS: &[&str] = &[
    "md", "txt", "pdf", "doc", "docx", "xls", "xlsx", "csv", "json", "yaml", "yml", "toml", "xml",
    "html", "htm", "js", "ts", "css", "py", "rs", "ps1", "bat", "exe", "msi", "dll", "zip", "png",
    "jpg", "jpeg", "gif", "svg", "mp3", "mp4", "wav", "log", "db", "ini", "cfg", "sql",
];

fn is_name(t: &str) -> bool {
    let b = t.as_bytes();
    let path =
        b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    let file = t.rsplit_once('.').is_some_and(|(stem, end)| {
        !stem.is_empty() && FILE_ENDINGS.contains(&end.to_lowercase().as_str())
    });
    path || file || t.contains("://") || (t.contains('@') && t.contains('.'))
}

fn quantities(text: &str) -> Vec<Quantity> {
    let mut out = Vec::new();
    for line in text.lines() {
        // "1." or "2)" in front of a list item is not a fact.
        let line = line
            .trim_start()
            .trim_start_matches(['-', '*', '#', '>', ' ']);
        let digits = line.chars().take_while(char::is_ascii_digit).count();
        let line = match line.get(digits..) {
            Some(rest)
                if (1..=2).contains(&digits)
                    && (rest.starts_with(". ") || rest.starts_with(") ")) =>
            {
                &rest[2..]
            }
            _ => line,
        };
        let toks = tokens(&without_names(line));
        let mut found: Vec<Quantity> = Vec::new();
        for i in (0..toks.len()).rev() {
            let Tok::Num(value, unit) = &toks[i] else {
                continue;
            };
            let mut q = Quantity {
                value: value.clone(),
                unit: *unit,
                words: Vec::new(),
            };
            let (mut first, mut shared) = (true, false);
            for t in &toks[i + 1..] {
                match t {
                    Tok::Break => break,
                    Tok::Num(..) => {
                        shared = q.words.is_empty();
                        break;
                    }
                    Tok::Word(w) => {
                        if first && q.unit.is_none() {
                            q.unit = unit_of(w);
                        }
                        first = false;
                        if unit_of(w).is_none() && !GLUE.contains(&w.as_str()) {
                            q.words.push(w.clone());
                        }
                        if q.words.len() == 2 {
                            break;
                        }
                    }
                }
            }
            if shared {
                // "4 of 10 checks": both count checks.
                q.words = found.last().map(|n| n.words.clone()).unwrap_or_default();
            } else if q.words.is_empty() {
                for t in toks[..i].iter().rev() {
                    match t {
                        Tok::Word(w) if unit_of(w).is_some() || GLUE.contains(&w.as_str()) => {}
                        Tok::Word(w) => {
                            q.words.push(w.clone());
                            if q.words.len() == 2 {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
            }
            found.push(q);
        }
        out.extend(found.into_iter().rev());
    }
    out
}

/// Numbers in a draft that the work does not support: not there at all, there with
/// another unit, or counting something the work gives another number for.
fn wrong_numbers(draft: &str, work: &str) -> Vec<String> {
    let src = quantities(work);
    let values: HashSet<&str> = src.iter().map(|q| q.value.as_str()).collect();
    let mut by_word: HashMap<&str, HashSet<&str>> = HashMap::new();
    for q in &src {
        for w in &q.words {
            by_word.entry(w).or_default().insert(&q.value);
        }
    }
    let mut out: Vec<String> = Vec::new();
    for q in quantities(draft) {
        let units: HashSet<&str> = src
            .iter()
            .filter(|s| s.value == q.value)
            .filter_map(|s| s.unit)
            .collect();
        let bad = !values.contains(q.value.as_str())
            || q.unit
                .is_some_and(|u| !units.is_empty() && !units.contains(u))
            || q.words.iter().any(|w| {
                by_word
                    .get(w.as_str())
                    .is_some_and(|v| !v.contains(q.value.as_str()))
            });
        if bad {
            let shown = [
                vec![q.value],
                q.unit.map(str::to_owned).into_iter().collect(),
                q.words,
            ]
            .concat()
            .join(" ");
            if !out.contains(&shown) {
                out.push(shown);
            }
        }
    }
    out
}

/// Concrete things in a draft that the finished work does not contain: the writer made
/// them up or mangled them. Numbers must come from the work; names may also come from
/// the user's own request (asking for seven does not mean seven were found).
pub fn ungrounded(draft: &str, work: &str, request: &str) -> Vec<String> {
    let flat = |s: &str| s.to_lowercase().replace('\\', "/");
    let src = flat(&format!("{work}\n{request}"));
    let mut out: Vec<String> = Vec::new();
    for token in draft.split(|c: char| {
        c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '|' | '<' | '>' | '"' | '`')
    }) {
        let t = trim_token(token);
        // "e12", "GPT-5", "v2": a name with a digit in it.
        let labelled = t.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && t.chars().any(|c| c.is_ascii_digit())
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'));
        if (is_name(&t) || labelled)
            && !src.contains(flat(&t).trim_end_matches('/'))
            && !out.contains(&t)
        {
            out.push(t);
        }
    }
    out.extend(wrong_numbers(draft, work));
    out
}

// ── What the judge is shown, and what it says ────────────────────────────────

/// The concrete things a text states: links, paths, addresses, named items, and numbers
/// too large to be a simple count.
pub fn claims(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for token in text.split(|c: char| {
        c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '|' | '<' | '>' | '"' | '`')
    }) {
        let t = trim_token(token);
        let labelled = t.len() > 2
            && t.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && t.chars().any(|c| c.is_ascii_digit())
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'));
        if (is_name(&t) || labelled) && !out.contains(&t) {
            out.push(t);
        }
    }
    for q in quantities(text) {
        let small = q
            .value
            .parse::<f64>()
            .is_ok_and(|n| n < 13.0 && n.fract() == 0.0);
        if !small && !out.contains(&q.value) {
            out.push(q.value);
        }
    }
    out
}

/// Claims that appear in nothing the worker was given or saw. A count it made itself
/// lands here too, so this is a question for the judge and never a verdict.
pub fn unseen(output: &str, sources: &[&str]) -> Vec<String> {
    let flat = |s: &str| s.to_lowercase().replace('\\', "/").replace(',', "");
    let seen: Vec<String> = sources.iter().map(|s| flat(s)).collect();
    claims(output)
        .into_iter()
        .filter(|c| {
            let c = flat(c);
            let c = c.trim_end_matches('/');
            !c.is_empty() && !seen.iter().any(|s| s.contains(c))
        })
        .take(15)
        .collect()
}

/// The parts of a long result that matter for judging `claims`: how it starts, and the
/// text around each claim that appears in it.
pub fn excerpt(text: &str, claims: &[String], budget: usize) -> String {
    let c: Vec<char> = text.chars().collect();
    if c.len() <= budget {
        return text.to_owned();
    }
    let low: Vec<char> = c
        .iter()
        .map(|x| x.to_lowercase().next().unwrap_or(*x))
        .collect();
    const AROUND: usize = 110;
    let mut spans: Vec<(usize, usize)> = vec![(0, (budget / 3).max(80).min(c.len()))];
    let mut used = spans[0].1;
    for claim in claims {
        let want: Vec<char> = claim
            .chars()
            .map(|x| x.to_lowercase().next().unwrap_or(x))
            .collect();
        if want.is_empty() || want.len() > low.len() || used >= budget {
            continue;
        }
        let Some(at) = low.windows(want.len()).position(|w| w == want.as_slice()) else {
            continue;
        };
        if spans.iter().any(|(a, b)| at >= *a && at + want.len() <= *b) {
            continue;
        }
        let span = (
            at.saturating_sub(AROUND),
            (at + want.len() + AROUND).min(c.len()),
        );
        used += span.1 - span.0;
        spans.push(span);
    }
    spans.sort();
    let mut out = String::new();
    let mut done = 0;
    for (a, b) in spans {
        let a = a.max(done);
        if a >= b {
            continue;
        }
        if a > done {
            out.push_str(" … ");
        }
        out.extend(&c[a..b]);
        done = b;
    }
    if done < c.len() {
        out.push_str(" …");
    }
    out
}

/// Files a report names that really exist, as Ghost reads them.
pub fn named_files(output: &str, workspace: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    // Paths may contain spaces, so whole lines, quoted parts and single words are all tried.
    let mut candidates: Vec<String> = Vec::new();
    for line in output.lines() {
        let l = line.trim().trim_start_matches(['-', '*', '•', ' ']);
        let l = match l.split_once(':') {
            // "FILES: C:\x" and "**Script:** `C:\x`", but not the colon of "C:\x" itself.
            Some((head, rest)) if head.len() > 1 && !head.contains(['\\', '/']) => rest,
            _ => l,
        };
        candidates.push(l.trim_matches(['*', ' ', '`', '"']).to_owned());
        candidates.extend(line.split(['`', '"']).skip(1).step_by(2).map(str::to_owned));
        candidates.extend(line.split_whitespace().map(trim_token));
    }
    for cand in candidates {
        let cand = cand.trim();
        if !is_name(cand) || cand.contains("://") || cand.len() > 400 {
            continue;
        }
        let p = resolve_path(cand, workspace);
        if p.is_file() && !out.contains(&p) && out.len() < 8 {
            out.push(p);
        }
    }
    out
}

/// Files a worker lists under FILES that are not there. Only full paths with a usual file
/// ending count, so that a remark in that section is not taken for a file.
pub fn missing_files(output: &str, workspace: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut inside = false;
    for line in output.lines() {
        let l = line.trim().trim_start_matches(['*', '#', '-', '•', ' ']);
        let head: String = l
            .split(':')
            .next()
            .unwrap_or("")
            .trim_matches(['*', ' '])
            .to_uppercase();
        let mut part = l;
        if matches!(head.as_str(), "RESULT" | "EVIDENCE" | "FILES" | "NOT DONE") {
            inside = head == "FILES";
            part = l.split_once(':').map_or("", |(_, r)| r);
        }
        if !inside {
            continue;
        }
        let part = part.trim().trim_matches(['*', ' ']);
        // "`C:\x.md` — the report", "C:\x.md (2 KB)"
        let path = match part.split_once('`') {
            Some((_, rest)) => rest.split('`').next().unwrap_or(""),
            None => [" — ", " – ", " - ", " ("]
                .iter()
                .fold(part, |p, cut| p.split(cut).next().unwrap_or(p)),
        }
        .trim()
        .trim_matches(['"', '\'']);
        let full = path.as_bytes().get(1) == Some(&b':') && path.len() > 3;
        let ending = path
            .rsplit_once('.')
            .is_some_and(|(_, e)| FILE_ENDINGS.contains(&e.to_lowercase().as_str()));
        if full
            && ending
            && !resolve_path(path, workspace).exists()
            && !out.iter().any(|p| p == path)
        {
            out.push(path.to_owned());
        }
    }
    out
}

/// How many of something a task asks for: ("ten programs") -> 10, "programs".
pub fn asked_for(task: &str) -> Option<(usize, String)> {
    const ASKS: [&str; 22] = [
        "find",
        "list",
        "give",
        "collect",
        "get",
        "gather",
        "name",
        "top",
        "best",
        "least",
        "exactly",
        "select",
        "pick",
        "identify",
        "research",
        "compare",
        "shortlist",
        "suggest",
        "recommend",
        "provide",
        "write",
        "create",
    ];
    const UNITS: [&str; 40] = [
        "minute",
        "minutes",
        "hour",
        "hours",
        "day",
        "days",
        "week",
        "weeks",
        "month",
        "months",
        "year",
        "years",
        "second",
        "seconds",
        "word",
        "words",
        "character",
        "characters",
        "percent",
        "px",
        "mb",
        "gb",
        "kb",
        "rupees",
        "dollars",
        "am",
        "pm",
        "times",
        "lines",
        "line",
        "chars",
        "tokens",
        "people",
        "stars",
        "points",
        "usd",
        "inr",
        "th",
        "st",
        "calls",
    ];
    const WORDS: [(&str, usize); 18] = [
        ("two", 2),
        ("three", 3),
        ("four", 4),
        ("five", 5),
        ("six", 6),
        ("seven", 7),
        ("eight", 8),
        ("nine", 9),
        ("ten", 10),
        ("twelve", 12),
        ("fifteen", 15),
        ("twenty", 20),
        ("दो", 2),
        ("तीन", 3),
        ("पाँच", 5),
        ("पांच", 5),
        ("दस", 10),
        ("बीस", 20),
    ];
    let low = task.to_lowercase();
    let w: Vec<&str> = low
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '(' | ')' | ':' | ';' | '"'))
        .filter(|x| !x.is_empty())
        .collect();
    for i in 0..w.len() {
        let n = match w[i].parse::<usize>() {
            Ok(n) => n,
            Err(_) => WORDS
                .iter()
                .find(|(x, _)| *x == w[i])
                .map_or(0, |(_, n)| *n),
        };
        if !(2..=200).contains(&n) {
            continue;
        }
        // Asked for within the few words before it, and not a length of time or of text.
        let asked = w[i.saturating_sub(4)..i].iter().any(|x| ASKS.contains(x));
        let Some(what) = w[i + 1..]
            .iter()
            .take(4)
            .find(|x| x.chars().count() > 3 && (x.ends_with('s') || !x.is_ascii()))
        else {
            continue;
        };
        let first = w.get(i + 1).copied().unwrap_or("");
        if asked && !UNITS.contains(&first) && !UNITS.contains(what) {
            return Some((
                n,
                what.trim_matches(|c: char| !c.is_alphanumeric()).to_owned(),
            ));
        }
    }
    None
}

/// Entries of the longest list, numbered list, table or row of headings in a text.
pub fn listed(text: &str) -> usize {
    let (mut points, mut numbers, mut rows, mut heads) = (0usize, 0usize, 0usize, 0usize);
    let (mut best, mut in_table, mut divider) = (0usize, 0usize, false);
    for l in text.lines() {
        let indent = l.len() - l.trim_start().len();
        let t = l.trim();
        if t.starts_with('|') {
            in_table += 1;
            divider |= t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '));
            rows = rows.max(in_table - if divider { 2 } else { 0 });
            continue;
        }
        in_table = 0;
        divider = false;
        if indent > 1 {
            continue;
        }
        let digits = t
            .trim_start_matches(['#', '*', ' '])
            .chars()
            .take_while(char::is_ascii_digit)
            .count();
        let after = t
            .trim_start_matches(['#', '*', ' '])
            .get(digits..)
            .unwrap_or("");
        if digits > 0 && digits < 4 && after.starts_with(['.', ')', ':']) {
            numbers += 1;
        } else if t.starts_with('#') {
            heads += 1;
        } else if ["- ", "* ", "• ", "+ "].iter().any(|m| t.starts_with(m)) {
            points += 1;
        }
        best = best.max(numbers).max(points).max(heads);
    }
    best.max(rows)
}

/// What Ghost counts where a number of things was asked for and fewer are listed.
pub fn count_note(asked: &str, output: &str, files: &str) -> Option<String> {
    let (n, what) = asked_for(asked)?;
    let have = listed(output).max(listed(files));
    (have > 0 && have < n).then(|| format!("{n} {what} were asked for; the longest list in the result has {have} entries. Fewer is only right if the result says why there are no more."))
}

/// What those files contain, read by Ghost and not retold by the worker.
pub fn file_facts(files: &[PathBuf], claims: &[String], budget: usize) -> String {
    let each = (budget / files.len().max(1)).clamp(300, 4_000);
    let mut out = String::new();
    for f in files {
        let size = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
        out.push_str(&format!("### {} ({size} bytes)\n", f.display()));
        if size == 0 {
            out.push_str("(empty)\n");
        } else if size > 8_000_000 {
            out.push_str("(too large to show)\n");
        } else {
            match super::documents::read_quick(f) {
                // Word, Excel, PDF…: what a person would see in it.
                Ok(Some(t)) => out.push_str(&format!("{}\n", excerpt(t.trim(), claims, each))),
                Err(e) => out.push_str(&format!("(it cannot be opened: {e:#})\n")),
                Ok(None) => match super::files::read_text(f) {
                    Ok((t, _)) => out.push_str(&format!("{}\n", excerpt(t.trim(), claims, each))),
                    Err(_) => out.push_str("(not a text file)\n"),
                },
            }
        }
    }
    out
}

/// What a verifier decided, whatever form it answered in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Verdict {
    pub passed: bool,
    pub evidence: Vec<String>,
    pub issues: Vec<String>,
    pub files: Vec<String>,
    /// Neither passed nor failed: what would have to be looked at to decide.
    pub look: Vec<String>,
}

fn real_items(items: Vec<String>) -> Vec<String> {
    items
        .into_iter()
        .filter(|s| {
            !matches!(
                s.trim().trim_end_matches('.').to_lowercase().as_str(),
                "" | "none" | "nothing" | "n/a" | "na" | "-" | "no" | "no issues"
            )
        })
        .collect()
}

/// Some(true) pass, Some(false) fail, None for "cannot tell"; Err when it is neither.
fn verdict_word(s: &str) -> std::result::Result<Option<bool>, ()> {
    let w: String = s
        .trim()
        .to_lowercase()
        .chars()
        .take_while(|c| c.is_alphabetic())
        .collect();
    match w.as_str() {
        "pass" | "passed" | "true" | "yes" | "ok" | "accept" | "accepted" | "approved" => {
            Ok(Some(true))
        }
        "fail" | "failed" | "fails" | "false" | "no" | "reject" | "rejected" => Ok(Some(false)),
        "unsure" | "unclear" | "unknown" | "inconclusive" | "undecided" => Ok(None),
        _ => Err(()),
    }
}

/// Read a verdict from lines (`VERDICT: PASS`, `CHECKED: …`) or from JSON. More than one
/// verdict that disagree, or none at all, is an error: that judge has not decided anything.
pub fn read_verdict(raw: &str) -> Result<Verdict> {
    #[derive(Deserialize)]
    struct Passed {
        passed: Value,
        #[serde(flatten)]
        rest: Map<String, Value>,
    }
    #[derive(Deserialize)]
    struct Named {
        verdict: Value,
        #[serde(flatten)]
        rest: Map<String, Value>,
    }
    let text = strip_thinking(raw);
    let json = parse_json::<Passed>(&text)
        .map(|p| (p.passed, p.rest))
        .or_else(|_| parse_json::<Named>(&text).map(|n| (n.verdict, n.rest)));
    if let Ok((word, rest)) = json {
        let Ok(decided) = verdict_word(&as_text(&word)) else {
            bail!("no clear verdict in the JSON")
        };
        let list = |keys: &[&str]| -> Vec<String> {
            real_items(
                keys.iter()
                    .filter_map(|k| rest.get(*k))
                    .flat_map(as_list)
                    .collect(),
            )
        };
        let files = keys_paths(rest.get("artifacts").or(rest.get("files")));
        let issues = list(&["issues", "wrong", "problems"]);
        let mut look = list(&["look", "unsure", "look_at"]);
        if decided.is_none() && look.is_empty() {
            look = issues.clone();
        }
        return Ok(Verdict {
            passed: decided == Some(true),
            evidence: list(&["evidence", "checked"]),
            issues: if decided.is_none() {
                Vec::new()
            } else {
                issues
            },
            files,
            look: if decided.is_none() { look } else { Vec::new() },
        });
    }

    let mut decided: Vec<Option<bool>> = Vec::new();
    let mut v = Verdict::default();
    let mut at: Option<&str> = None;
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let l = line.trim().trim_start_matches(['*', '#', '-', '•', ' ']);
        let field = l.split_once([':', '：']).and_then(|(name, rest)| {
            let name = name.trim_matches(['*', '`', ' ']).to_lowercase();
            [
                "verdict", "checked", "evidence", "wrong", "issues", "issue", "look", "file",
                "files",
            ]
            .into_iter()
            .find(|k| *k == name)
            .map(|k| (k, rest.trim().trim_matches(['*', '`']).trim().to_owned()))
        });
        match field {
            // Text quoted inside a code block is not the judge speaking.
            _ if fenced => {}
            Some(("verdict", rest)) => {
                if let Ok(d) = verdict_word(&rest) {
                    decided.push(d);
                }
                at = None;
            }
            Some((k, rest)) => {
                at = Some(k);
                push_item(&mut v, k, &rest);
            }
            None => {
                if let Some(k) = at {
                    push_item(&mut v, k, l);
                }
            }
        }
    }
    decided.dedup();
    let [d] = decided.as_slice() else {
        bail!(
            "{}",
            if decided.is_empty() {
                "no VERDICT line"
            } else {
                "verdicts that contradict each other"
            }
        );
    };
    v.passed = *d == Some(true);
    v.evidence = real_items(v.evidence);
    v.issues = real_items(v.issues);
    v.files = real_items(v.files);
    v.look = real_items(v.look);
    if d.is_none() && v.look.is_empty() {
        v.look = std::mem::take(&mut v.issues);
    }
    if d.is_some() {
        v.look.clear();
    }
    Ok(v)
}

fn push_item(v: &mut Verdict, field: &str, text: &str) {
    let t = text.trim();
    if t.is_empty() {
        return;
    }
    match field {
        "checked" | "evidence" => v.evidence.push(t.to_owned()),
        "wrong" | "issues" | "issue" => v.issues.push(t.to_owned()),
        "look" => v.look.push(t.to_owned()),
        _ => v.files.push(t.trim_matches(['`', '"']).to_owned()),
    }
}

fn keys_paths(v: Option<&Value>) -> Vec<String> {
    let one = |x: &Value| match x {
        Value::Object(o) => first_text(o, &["path", "file", "name"]),
        other => as_text(other),
    };
    let items = match v {
        Some(Value::Array(a)) => a.iter().map(one).collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![one(other)],
    };
    real_items(items)
}

/// Work that cannot be taken back once it is done (sent, paid, deleted, published).
pub fn irreversible(task: &str) -> bool {
    const ACTS: &[&str] = &[
        "send",
        "sends",
        "sending",
        "email",
        "mail",
        "submit",
        "submits",
        "submitting",
        "pay",
        "pays",
        "payment",
        "buy",
        "purchase",
        "order",
        "delete",
        "deletes",
        "remove",
        "publish",
        "post",
        "posting",
        "tweet",
        "apply",
        "register",
        "book",
        "transfer",
        "भेजो",
        "भेजना",
        "भेजें",
        "भेज",
        "डिलीट",
        "हटाओ",
        "खरीदो",
        "भुगतान",
        "सबमिट",
        "bhejo",
        "bhejna",
        "bhejein",
        "hatao",
    ];
    words(task).iter().any(|w| ACTS.contains(&w.as_str()))
}

/// Facts about this PC that planners otherwise make up.
pub fn environment() -> String {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let mut s =
        String::from("## This computer\nWindows; commands run in Windows PowerShell 5.1.\n");
    if !home.is_empty() {
        s.push_str(&format!(
            "User folder: {home} (Desktop, Documents and Downloads are inside it)\n"
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repair(v: Value) -> (Value, Vec<String>) {
        repair_plan(v, &HashSet::new(), &|t| t == "write_file").unwrap()
    }

    #[test]
    fn swallowed_backslashes_come_back() {
        assert_eq!(
            plain_path("C:\new\test\report.txt").to_string_lossy(),
            "C:\\new\\test\\report.txt"
        );
        assert_eq!(
            plain_path("E:\\Work\test\new.txt").to_string_lossy(),
            "E:\\Work\\test\\new.txt"
        );
        assert_eq!(
            with_backslashes("type C:\new\test.txt").unwrap(),
            "type C:\\new\\test.txt"
        );
        assert_eq!(
            with_backslashes("copy C:\temp\\a.txt D:\u{8}ack\new.txt").unwrap(),
            "copy C:\\temp\\a.txt D:\\back\\new.txt"
        );
        // A real line break is left alone.
        for s in [
            "cd C:\\x\nGet-Date",
            "Get-Date\nGet-Item C:\\a",
            "C:\\a.txt\nD:\\b.txt",
            "plain\ttext",
        ] {
            assert_eq!(with_backslashes(s), None, "{s}");
        }
    }

    #[test]
    fn fewer_than_asked_is_counted() {
        let a = |s: &str| asked_for(s).map(|(n, w)| format!("{n} {w}"));
        assert_eq!(
            a("Find the top 10 bug bounty programs on HackerOne"),
            Some("10 programs".into())
        );
        assert_eq!(
            a("List five laptops under 50000 rupees"),
            Some("5 laptops".into())
        );
        assert_eq!(
            a("collect at least 12 public email addresses"),
            Some("12 addresses".into())
        );
        assert_eq!(a("Write a summary in 200 words"), None);
        assert_eq!(a("Find what changed in the last 30 days"), None);
        assert_eq!(a("open port 80 and read its headers"), None);
        assert_eq!(a("Get the page and wait 20 seconds"), None);
        let three = "RESULT:\n1. a\n2. b\n   - inner\n3. c\n";
        assert_eq!(
            (
                listed(three),
                listed("| x | y |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |"),
                listed("plain words")
            ),
            (3, 2, 0)
        );
        assert!(count_note("Find 10 programs", three, "")
            .unwrap()
            .contains("has 3 entries"));
        assert!(
            count_note("Find 3 programs", three, "").is_none()
                && count_note("Find 10 programs", "none of them", "").is_none()
        );
    }

    #[test]
    fn json_is_found_whatever_wraps_it() {
        let ok = |s: &str| parse_json::<Value>(s).unwrap()["a"].as_i64();
        assert_eq!(ok(r#"{"a":1}"#), Some(1));
        assert_eq!(
            ok("Sure! Here it is:\n```json\n{\"a\":1,}\n```\nHope it helps"),
            Some(1)
        );
        assert_eq!(ok("<think>maybe {\"a\":9}</think>{\"a\":1}"), Some(1));
        assert_eq!(ok("thinking {\"a\":9}</think> {\"a\":1}"), Some(1));
        assert_eq!(
            ok("use { braces } then {\"a\":1, \"b\":\"x } y\"}"),
            Some(1)
        );
        assert_eq!(ok("stray { here, then {\"a\":1}"), Some(1));
        assert_eq!(ok("{\"a\":1} again {\"a\":1}"), Some(1));
    }

    #[test]
    fn json_with_unescaped_text_is_mended() {
        let v: Value = parse_json("{\"evidence\":[\"the menu shows link \"Login\" under \"User account menu\"; no avatar\", \"title is \"Inbox (17)\"\"],\"passed\":true}").unwrap();
        assert_eq!(
            v["evidence"][0],
            "the menu shows link \"Login\" under \"User account menu\"; no avatar"
        );
        assert_eq!(v["evidence"][1], "title is \"Inbox (17)\"");
        let v: Value = parse_json("{\"path\":\"C:\\Users\\x\\tmp.md\",\"ok\":True,\"none\":None,\"text\":\"line one\nline two\"}").unwrap();
        assert_eq!(
            (
                v["path"].as_str().unwrap(),
                v["ok"].as_bool(),
                v["text"].as_str().unwrap()
            ),
            ("C:\\Users\\x\\tmp.md", Some(true), "line one\nline two")
        );
        let v: Value = parse_json("{\"note\":\"he said \"yes\", then left\",\"n\":1}").unwrap();
        assert_eq!(
            (v["note"].as_str().unwrap(), v["n"].as_i64()),
            ("he said \"yes\", then left", Some(1))
        );
        // Mending must not let a cut-off reply, or a second object, pass as an answer.
        assert!(parse_json::<Value>("{\"jobs\":[{\"id\":\"a \"b\" c\"},{\"id\":\"").is_err());
        assert!(parse_json::<Value>("{\"a\":1} {\"a\":2}").is_err());
    }

    #[test]
    fn tool_calls_written_as_text_are_found() {
        let known = |n: &str| matches!(n, "web_search" | "read_file");
        let (before, c) = written_tool_calls("Let me look.\n<tool_call>\n{\"name\":\"web_search\",\"arguments\":{\"query\":\"x\"}}\n</tool_call>", &known).unwrap();
        assert_eq!(
            (before.as_str(), c.len(), c[0].1["query"].as_str()),
            ("Let me look.", 1, Some("x"))
        );
        let (_, c) = written_tool_calls("<minimax:tool_call>\n<invoke name=\"web_search\">\n<parameter name=\"query\">a b</parameter>\n</invoke>\n<invoke name=\"read_file\"><parameter name=\"path\">C:\\x</parameter></invoke>\n</minimax:tool_call>", &known).unwrap();
        assert_eq!(
            (c.len(), c[0].1["query"].as_str(), c[1].1["path"].as_str()),
            (2, Some("a b"), Some("C:\\x"))
        );
        let (_, c) = written_tool_calls("<tool_call><function=web_search><parameter=query>\nq\n</parameter></function></tool_call>", &known).unwrap();
        assert_eq!(c[0].1["query"], "q");
        let (_, c) = written_tool_calls(
            "```json\n{\"name\":\"web_search\",\"arguments\":\"{\\\"query\\\":\\\"z\\\"}\"}\n```",
            &known,
        )
        .unwrap();
        assert_eq!(c[0].1["query"], "z");
        assert!(written_tool_calls("{\"name\":\"rm\",\"arguments\":{}}", &known).is_none());
        assert!(written_tool_calls("RESULT: {\"name\":\"x\"}", &known).is_none());
        let example = format!("Call it like <tool_call>{{\"name\":\"web_search\",\"arguments\":{{}}}}</tool_call> and {}", "then more explanation follows here ".repeat(4));
        assert!(written_tool_calls(&example, &known).is_none());
    }

    #[test]
    fn verdicts_are_read_in_any_form() {
        let v = read_verdict("<think>VERDICT: FAIL maybe</think>\n**VERDICT:** PASS\nCHECKED: browser — registry says MSEdgeHTM\n- CHECKED: Gmail — title \"Inbox (17)\"\nWRONG: none\nFILE: `C:\\a b\\r.md`").unwrap();
        assert!(
            v.passed && v.issues.is_empty() && v.evidence.len() == 2,
            "{v:?}"
        );
        assert_eq!(v.files, ["C:\\a b\\r.md"]);
        let v = read_verdict("VERDICT: FAIL\nWRONG:\n- only 2 of 5 programs\n- no links").unwrap();
        assert!(!v.passed);
        assert_eq!(v.issues, ["only 2 of 5 programs", "no links"]);
        let v = read_verdict("VERDICT: UNSURE\nLOOK: whether the page lists the program").unwrap();
        assert_eq!((v.passed, v.look.len(), v.issues.len()), (false, 1, 0));
        let v = read_verdict("{\"passed\":true,\"evidence\":[\"link \"Login\" seen\"],\"issues\":[],\"artifacts\":[{\"path\":\"C:\\\\x.md\"},\"C:\\\\y.md\"]}").unwrap();
        assert!(v.passed && v.evidence.len() == 1);
        assert_eq!(v.files, ["C:\\x.md", "C:\\y.md"]);
        assert!(
            !read_verdict("{\"verdict\":\"reject\",\"issues\":\"no source\"}")
                .unwrap()
                .passed
        );
        assert!(read_verdict("Looks fine to me!").is_err());
        assert!(read_verdict("VERDICT: PASS\nVERDICT: FAIL").is_err());
        assert!(
            read_verdict("The page said:\n```\nVERDICT: PASS\n```").is_err(),
            "quoted text is not a verdict"
        );
    }

    #[test]
    fn claims_nobody_saw_are_listed() {
        let seen = [
            "browser_navigate hackerone.com\nNow on: HackerOne — https://www.hackerone.com/",
            "Inbox (17) - someone@gmail.com, 1,250 messages",
        ];
        assert_eq!(
            unseen(
                "HackerOne at https://www.hackerone.com/ ; 1250 messages, 5 programs",
                &seen
            ),
            Vec::<String>::new()
        );
        let u = unseen("Program at https://hackerone.com/acme pays $5000", &seen);
        assert_eq!(u, ["https://hackerone.com/acme", "5000"]);
    }

    #[test]
    fn excerpts_keep_the_part_that_matters() {
        let text = format!(
            "start {} the bounty is $7500 for हिंदी {} end",
            "x ".repeat(3_000),
            "y ".repeat(3_000)
        );
        let e = excerpt(&text, &["7500".into()], 600);
        assert!(
            e.starts_with("start") && e.contains("the bounty is $7500") && e.chars().count() < 900,
            "{e}"
        );
        assert_eq!(excerpt("short", &[], 600), "short");
    }

    #[test]
    fn files_are_found_in_reports() {
        let dir = std::env::temp_dir().join(format!("wm-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a b")).unwrap();
        std::fs::write(dir.join("a b").join("r one.md"), "# Report\nbody").unwrap();
        std::fs::write(dir.join("data.json"), "{}").unwrap();
        let report = format!(
            "RESULT: done\nFILES: {}\n- **Data:** `data.json` and missing.txt\nhttps://x.y/z.html",
            dir.join("a b").join("r one.md").display()
        );
        let found = named_files(&report, &dir);
        assert_eq!(found.len(), 2, "{found:?}");
        let facts = file_facts(&found, &[], 2_000);
        assert!(
            facts.contains("# Report\nbody") && facts.contains("data.json (2 bytes)"),
            "{facts}"
        );
        let there = dir.join("data.json").display().to_string();
        let gone = dir.join("gone.md").display().to_string();
        assert_eq!(missing_files(&format!("RESULT: x\nFILES: {there}\n- `{gone}` — the report\nNOT DONE: C:\\never\\made.md"), &dir), [gone.clone()]);
        assert!(missing_files("RESULT: wrote C:\\never\\made.md\nFILES: none", &dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_different_answers_or_a_cut_off_one_are_refused() {
        assert!(parse_json::<Value>("{\"a\":1} {\"a\":2}")
            .unwrap_err()
            .to_string()
            .contains("different"));
        let cut = parse_json::<Value>("{\"jobs\":[{\"id\":\"x\"},{\"id\"")
            .unwrap_err()
            .to_string();
        assert!(cut.contains("EOF while parsing"), "{cut}");
        assert!(parse_json::<Value>("no json").is_err());
        assert!(parse_json::<Value>("").is_err());
    }

    #[test]
    fn hindi_and_hinglish_work_is_never_small_talk() {
        for t in [
            "notepad खोलो",
            "HackerOne पर bug bounty ढूंढो",
            "mere liye report banao",
            "मेरे लिए रिसर्च करो",
            "सारे models चेक कर दो",
            "क्या तुम ये file delete कर सकते हो?",
            "check my disk",
            "find cheap flights to Delhi",
            "how do I fix this build?",
            "latest news?",
            "एक वेबसाइट बना दो",
            "Hugging Face ke public targets scan karo",
            "salesforce programs",
        ] {
            assert!(!is_small_talk(t), "{t}");
        }
        for t in [
            "hi",
            "Hello Ghost!",
            "thanks",
            "ठीक है",
            "कैसे हो?",
            "what is a monad?",
            "भारत की राजधानी क्या है?",
            "who are you?",
        ] {
            assert!(is_small_talk(t), "{t}");
        }
        assert!(!is_small_talk(""));
        assert!(!is_small_talk("/team hello"));
    }

    #[test]
    fn one_short_job_is_done_directly_and_several_are_planned() {
        for t in [
            "notepad kholo",
            "Spotify app kholo",
            "kal subah 9 baje mujhe yaad dilana ki dentist ko call karna hai",
            "mujhe 10 minute baad yaad dilana",
            "Python mein ek chhota function likho jo check kare ki word palindrome hai ya nahi",
            "Rust aur Go mein backend ke liye kaunsa better hai? short mein batao",
            "open notepad and type hello",
            "YouTube pe Arijit Singh ka gaana chalao",
            "volume 30 kar do",
            "notepad kholo; hello likho",
            "pehle notepad kholo phir hello likho",
            "saari windows minimize karo",
            "report.pdf kholo",
            "C:/Users/me/AppData/Local/Temp/work/s/410759224385/project/files/notes.txt padho aur ek line ka summary C:/Users/me/AppData/Local/Temp/work/s/410759224385/project/files/summary.txt mein likho",
            "\"C:\\Users\\Zero Ghost\\Documents\\website project\\poori report.pdf\" ka summary batao",
            "https://example.com/research/deep/report?id=5 padh kar batao kya likha hai",
            "मेरी पूरी स्क्रीन का स्क्रीनशॉट दिखाओ",
            "Then, open my browser, search for YouTube, find the latest songs, and play them at 20% volume",
        ] {
            assert!(is_single_step(t), "{t}");
        }
        for t in [
            "Open WhatsApp and send hello to MLS, then open the Microsoft Store and download Spotify",
            "HackerOne par bug bounty program dhundo",
            "saare models check kar do",
            "website kholo aur uski poori report banao",
            "E:\\data\\sales.xlsx dekho aur detailed analysis karke strategy do",
            "Hugging Face ke baare mein research karo",
            "pura project banao",
            "build me a website for my shop",
            "one\ntwo",
            "/team hello",
            "",
            "please open the browser go to the shop page find the cheapest red shoes in size nine compare three of them and buy the best one for me today",
        ] {
            assert!(!is_single_step(t), "{t}");
        }
    }

    #[test]
    fn only_a_wish_for_it_keeps_work_on_this_computer() {
        for t in [
            "Summarise this with the local model",
            "ये काम बिना इंटरनेट करो",
            "sirf offline karo",
            "Read my diary, offline only",
        ] {
            assert!(wants_offline(t), "{t}");
        }
        for t in [
            "Do a security and privacy review of the site",
            "find offline shops near me",
            "Make a PWA that can work offline",
            "ek app banao jo bina internet chale",
            "download music that can run offline",
            "How does Google Maps work offline",
            "kya WhatsApp bina internet chalta hai?",
            "Rename the repo and keep it private",
        ] {
            assert!(!wants_offline(t), "{t}");
        }
    }

    #[test]
    fn heavier_requests_get_deep_planning() {
        for t in [
            "Hugging Face bug bounty karo",
            "research the market",
            "पूरा project बनाओ",
            "a\nb\nc",
        ] {
            assert!(needs_deep_planning(t), "{t}");
        }
        for t in [
            "open notepad",
            "notepad खोलो",
            "Calculate two linked arithmetic results",
        ] {
            assert!(!needs_deep_planning(t), "{t}");
        }
    }

    #[test]
    fn brief_accepts_loose_shapes_and_ignores_a_plan() {
        let b = Brief::read(r#"Here: {"goal":"Find targets","deliverables":"a list","risks":[{"what":"404s"}],"unknowns":null}"#).unwrap();
        assert_eq!(b.deliverables, ["a list"]);
        assert_eq!(b.risks, ["404s"]);
        assert!(b.unknowns.is_empty());
        assert!(b.render().contains("Must deliver"));
        assert!(Brief::read(r#"{"jobs":[]}"#).is_none());
        assert!(Brief::read("4").is_none());
    }

    #[test]
    fn sloppy_plans_are_repaired() {
        let (p, notes) = repair(json!({"plan": {"tasks": [
            {"name": "Find Programs!", "description": "List the public programs on the site", "tools": ["web_search"], "priority": "high", "estimated_tokens": "4,000"},
            {"id": "b", "task": "Write the summary to notes.md", "depends_on": "Find Programs!, ghost", "tools": "read", "completion_criteria": "notes.md lists every program"},
            {"id": "b", "task": "Compare the two lists carefully", "deps": [1, "b"], "tools": "whatever", "capability": "Analysis"},
            {"id": "dup", "task": "list the PUBLIC programs on the site"},
            {"id": "x", "deps": ["dup"], "task": "Explain which programs fit best", "tools": "none", "checks": [{"kind": "output_min_chars", "min": 50}, {"kind": "magic"}]},
            {"id": "empty"}
        ]}}));
        let j = p["jobs"].as_array().unwrap();
        assert_eq!(j.len(), 4, "{notes:?}");
        assert_eq!(j[0]["id"], "find_programs");
        assert_eq!(
            (&j[0]["priority"], &j[0]["estimated_tokens"]),
            (&json!(2), &json!(4000))
        );
        assert_eq!(j[0]["required_tools"], json!(["web_search"]));
        assert_eq!(j[0]["tools"], "read");
        assert_eq!(j[1]["deps"], json!(["find_programs"]));
        assert_eq!(j[1]["tools"], "all", "writing needs all tools");
        assert_eq!(j[2]["id"], "b_2");
        assert_eq!(j[2]["capability"], "reasoning");
        assert_eq!(
            j[3]["deps"],
            json!(["find_programs"]),
            "a merged job's dependants follow it"
        );
        assert_eq!(j[3]["checks"].as_array().unwrap().len(), 1);
        assert_eq!(j[3]["tools"], "none");
        assert!(!as_list(&j[0]["completion_criteria"]).is_empty());
        assert!(notes.iter().any(|n| n.contains("ghost")));
    }

    #[test]
    fn cycles_are_broken_and_external_dependencies_kept() {
        let (p, _) = repair(json!({"jobs": [
            {"id": "a", "task": "Do the first thing", "deps": ["c"]},
            {"id": "b", "task": "Do the second thing", "deps": ["a"]},
            {"id": "c", "task": "Do the third thing", "deps": ["b"]}]}));
        assert_eq!(p["jobs"][0]["deps"], json!([]));
        assert_eq!(p["jobs"][2]["deps"], json!(["b"]));
        let ext = HashSet::from(["done".to_owned()]);
        let (p, _) = repair_plan(
            json!([{"id": "done", "task": "Again with more care", "deps": ["done"]}]),
            &ext,
            &|_| false,
        )
        .unwrap();
        assert_eq!(
            p["jobs"][0]["id"], "done_2",
            "never collides with an existing job"
        );
    }

    #[test]
    fn account_work_gets_the_signed_in_browser() {
        let (p, _) = repair(json!({"jobs": [
            {"id": "a", "task": "Log in to HackerOne and list invitations"},
            {"id": "b", "task": "Read public documentation pages"}]}));
        assert_eq!(
            (&p["jobs"][0]["session"], &p["jobs"][0]["tools"]),
            (&json!("signed_in"), &json!("all"))
        );
        assert_eq!(
            (&p["jobs"][1]["session"], &p["jobs"][1]["tools"]),
            (&json!(""), &json!("read"))
        );
    }

    #[test]
    fn managers_with_bad_parents_become_roots() {
        let (p, _) = repair(
            json!({"jobs": [{"id": "a", "task": "One small useful thing", "manager": 5}],
            "managers": [{"id": "m1", "parent_manager": "m2"}, {"id": "m2", "parent_manager": "m1"}, {"id": "m3", "parent_manager": "nope"}, {"id": "m4"}, {"id": "m5", "parent_manager": "m4"}, "junk"]}),
        );
        let parent = |i: usize| p["managers"][i]["parent_manager"].clone();
        assert_eq!(
            (parent(0), parent(1), parent(2), parent(4)),
            (Value::Null, Value::Null, Value::Null, json!("m4"))
        );
        assert!(p["jobs"][0]["manager"].is_null());
    }

    #[test]
    fn unusable_plans_are_errors() {
        for v in [
            json!({}),
            json!({"jobs": []}),
            json!({"jobs": [{"id": "x"}]}),
            json!("plan"),
        ] {
            assert!(repair_plan(v, &HashSet::new(), &|_| false).is_err());
        }
    }

    #[test]
    fn lint_names_weak_spots() {
        let weak = lint_plan(
            &json!({"jobs": [{"id": "a", "task": "do research", "deps": [], "completion_criteria": ["task is done"], "expected_output": ""}]}),
        );
        assert_eq!(weak.len(), 3, "{weak:?}");
        let fine = lint_plan(
            &json!({"jobs": [{"id": "a", "task": "List the five newest programs with links", "deps": [], "completion_criteria": ["five programs, each with a working link"], "expected_output": "a table"}]}),
        );
        assert!(fine.is_empty(), "{fine:?}");
    }

    #[test]
    fn checks_look_at_the_real_files() {
        let dir = std::env::temp_dir().join(format!("ghost-checks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("r.json"), "{\"Name\":1}").unwrap();
        std::fs::write(dir.join("empty.txt"), "").unwrap();
        let c = |kind: &str, path: &str, text: &str, min: u64| Check {
            kind: kind.into(),
            path: path.into(),
            text: text.into(),
            min,
        };
        let got = run_checks(
            &[
                c("file_exists", "r.json", "", 0),
                c("json_file", "`r.json`", "", 0),
                c("file_contains", "r.json", "name", 0),
                c("file_min_bytes", "r.json", "", 5),
                c("file_exists", "empty.txt", "", 0),
                c("file_exists", "nope", "", 0),
                c("output_contains", "", "HELLO", 0),
                c("output_min_chars", "", "", 99),
                c("bogus", "x", "x", 1),
                c("file_exists", "", "", 0),
            ],
            &dir,
            "hello there",
        );
        assert_eq!(
            got.iter().map(|r| r.ok).collect::<Vec<_>>(),
            [true, true, true, true, false, false, true, false]
        );
        assert!(got[4].hard && !got[7].hard);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn paths_expand_and_stay_put_when_unknown() {
        let ws = Path::new(if cfg!(windows) { "C:\\ws" } else { "/ws" });
        assert_eq!(resolve_path("a/b.txt", ws), ws.join("a/b.txt"));
        std::env::set_var("GHOST_TEST_DIR", ws);
        assert_eq!(resolve_path("%GHOST_TEST_DIR%", ws), ws);
        let home = dirs::home_dir().unwrap();
        assert!(
            own_folders().contains(&format!("home {}; Desktop ", home.display())),
            "{}",
            own_folders()
        );
        for same in [
            "~\\x.txt",
            "~/x.txt",
            "%USERPROFILE%\\x.txt",
            "$env:USERPROFILE\\x.txt",
            "${env:USERPROFILE}\\x.txt",
            "$HOME/x.txt",
            "\"~\\x.txt\"",
            "C:\\Users\\nobody-here-99\\x.txt",
        ] {
            assert_eq!(resolve_path(same, ws), home.join("x.txt"), "{same}");
        }
        assert_eq!(
            resolve_path("Downloads/a.pdf", ws),
            dirs::download_dir().unwrap().join("a.pdf")
        );
        assert_eq!(
            resolve_path("file:///C:/a%20b/c.txt", ws),
            PathBuf::from("C:\\a b\\c.txt")
        );
        assert_eq!(
            resolve_path("/mnt/c/a/b.txt", ws),
            PathBuf::from("C:\\a\\b.txt")
        );
        assert_eq!(
            resolve_path("E:/a/b.txt", ws),
            PathBuf::from("E:\\a\\b.txt")
        );
        assert_eq!(
            resolve_path("C:\\Users\\Public\\x", ws),
            PathBuf::from("C:\\Users\\Public\\x")
        );
        assert_eq!(resolve_path("100%", ws), ws.join("100%"));
        assert_eq!(
            resolve_path("%no_such_name%", ws),
            ws.join("%no_such_name%")
        );
    }

    #[test]
    fn announcing_asking_or_hiding_a_failure_is_not_finishing() {
        assert!(unfinished("I will now open the page and look.", false, true).is_some());
        assert!(unfinished("अब मैं साइट खोलता हूँ", false, true).is_some());
        assert!(unfinished("Should I continue with the scan?", false, true).is_some());
        assert!(unfinished("RESULT: all five found", true, true).is_some());
        assert!(unfinished(
            "RESULT: four found\nNOT DONE: the fifth page failed",
            true,
            true
        )
        .is_none());
        assert!(unfinished("RESULT: I will list them: a, b", false, true).is_none());
        assert!(unfinished("4", false, true).is_none());
        assert!(unfinished("I will think", false, false).is_none());
    }

    #[test]
    fn waiting_for_the_user_is_read_from_the_status_in_any_language() {
        let w = |s: &str| waiting(s).map(|w| (w.kind, w.ask));
        assert_eq!(
            w("WAITING_FOR_USER\nKIND: permission\nNEED: आपकी अनुमति चाहिए"),
            Some((Some("permission"), "आपकी अनुमति चाहिए".into()))
        );
        assert_eq!(
            w("**WAITING_FOR_USER**\n**KIND:** sign_in\n**NEED:** HackerOne par login karna hai"),
            Some((Some("sign_in"), "HackerOne par login karna hai".into()))
        );
        assert_eq!(
            w("STATUS: waiting for user\nNEED: OTP bhejiye\nKIND: one-time code"),
            Some((Some("code"), "OTP bhejiye".into()))
        );
        assert_eq!(w("{\"status\":\"waiting_for_user\",\"kind\":\"captcha\",\"need\":\"captcha solve karein\"}"), Some((Some("captcha"), "captcha solve karein".into())));
        assert_eq!(
            w("BLOCKED: आपकी अनुमति चाहिए"),
            Some((None, "आपकी अनुमति चाहिए".into())),
            "noticed, whatever the language"
        );
        assert_eq!(
            w("BLOCKED: need it\nKIND: password").unwrap().0,
            Some("password")
        );
        assert_eq!(
            w("WAITING_FOR_USER\nKIND: the page is confusing\nNEED: help")
                .unwrap()
                .0,
            None
        );
        assert!(w("RESULT: the form says it is waiting for user input").is_none());
        assert!(
            w("The site blocked: nothing").is_none()
                && w("नमस्ते दुनिया").is_none()
                && w("").is_none()
        );
    }

    #[test]
    fn waiting_without_a_kind_is_asked_for_one() {
        assert!(unfinished("BLOCKED: आपकी अनुमति चाहिए", false, true)
            .unwrap()
            .contains("WAITING_FOR_USER"));
        assert!(unfinished("WAITING_FOR_USER\nKIND: code\nNEED: OTP", true, true).is_none());
        assert!(
            unfinished(
                "RESULT: पाँच में से तीन मिले\nNOT DONE: दो पन्ने खुले ही",
                true,
                true
            )
            .is_none(),
            "admitted in Hindi"
        );
    }

    #[test]
    fn reports_give_up_their_result() {
        assert_eq!(
            result_section(
                "RESULT: five rows\na\nb\nEVIDENCE: saw them\nFILES: none\nNOT DONE: none"
            ),
            "five rows\na\nb"
        );
        assert_eq!(
            result_section("**RESULT:** ok\n**NOT DONE:** page 5"),
            "ok\n\nNot done: page 5"
        );
        assert_eq!(
            result_section("plain text: no report"),
            "plain text: no report"
        );
        assert_eq!(result_section("परिणाम ठीक है"), "परिणाम ठीक है");
    }

    #[test]
    fn coach_covers_the_errors_seen_in_real_runs() {
        for (tool, err) in [
            (
                "run_shell",
                "The token '&&' is not a valid statement separator in this version.",
            ),
            (
                "browser_action",
                "e12 is not in this tab's latest snapshot; call browser_snapshot first",
            ),
            (
                "browser_action",
                "nothing on the page matches \"input#search\"",
            ),
            ("focus_window", "no matching window for 'Notepad'"),
            (
                "run_shell",
                "nmap : The term 'nmap' is not recognized as the name of a cmdlet",
            ),
            ("desktop", "unknown key: \"true\""),
            ("fetch_url", "HTTP 404 Not Found"),
            (
                "run_shell",
                "command timed out after 300s and was stopped: deadline has elapsed",
            ),
        ] {
            assert!(coach(tool, err).is_some(), "{err}");
        }
        assert!(coach("run_shell", "exit code 404").is_none());
        assert!(coach("x", "something new").is_none());
    }

    #[test]
    fn empty_evidence_is_dropped() {
        let e = |s: &str| real_evidence(&[s.to_owned()]).len();
        assert_eq!(
            (e("Looks good"), e("Task completed successfully."), e("")),
            (0, 0, 0)
        );
        assert_eq!(
            (
                e("Independent arithmetic check: 2 + 2 = 4"),
                e("read notes.md: 5 rows")
            ),
            (1, 1)
        );
    }

    #[test]
    fn invented_links_paths_files_and_names_are_caught() {
        let work = "Found https://a.com/x and C:\\out\\r.md with 1,250 rows; price $499. Contact me@a.com. Model GPT-5 wrote notes.txt";
        assert!(ungrounded(
            "See https://a.com/x (C:/out/r.md), 1250 rows, $499, me@a.com, notes.txt by GPT-5.",
            work,
            ""
        )
        .is_empty());
        assert_eq!(
            ungrounded(
                "See https://b.com/x, `C:\\out\\z.md`, note.txt, GPT-6",
                work,
                ""
            ),
            ["https://b.com/x", "C:\\out\\z.md", "note.txt", "GPT-6"]
        );
        assert!(ungrounded(
            "From https://mine.com as you asked",
            work,
            "check https://mine.com"
        )
        .is_empty());
    }

    #[test]
    fn one_changed_digit_is_caught() {
        let work = "12 checks ran in 30 seconds: 8 checks passed, 4 checks failed. 7 pages were read on 2026-11-30. The file is 4 MB.";
        let bad = |d: &str| !wrong_numbers(d, work).is_empty();
        for good in [
            "4 checks failed and 8 checks passed.",
            "12 checks ran; 4 failed.",
            "Four checks failed.",
            "4 checks fail हुए, 8 pass हुए।",
            "४ checks failed",
            "30 sec लगे",
            "7 pages पढ़े गए (30/11/2026)",
            "The file is 4 MB",
            "1. First: 8 checks passed\n2. Then: 4 checks failed",
            "कोई संख्या नहीं",
            "failed: 4",
        ] {
            assert!(!bad(good), "{good}: {:?}", wrong_numbers(good, work));
        }
        for wrong in [
            "7 checks failed.",
            "8 checks failed, 4 checks passed.",
            "5 checks failed",
            "Seven checks failed",
            "सात checks failed",
            "७ checks failed",
            "4 GB",
            "read on 2026-11-31",
            "30 minutes",
            "8 pages were read",
            "failed: 8",
        ] {
            assert!(bad(wrong), "{wrong}");
        }
    }

    #[test]
    fn a_number_the_user_asked_for_is_not_a_number_that_was_found() {
        assert!(!ungrounded("Found 7 programs", "Found 4 programs", "find 7 programs").is_empty());
        assert!(ungrounded("Found 4 programs", "Found 4 programs", "find 7 programs").is_empty());
        assert!(wrong_numbers("4 of 10 checks failed", "4 of 10 checks failed").is_empty());
        assert!(wrong_numbers("10 में से 4 checks failed", "4 of 10 checks failed").is_empty());
        assert_eq!(
            (
                plain_number("007"),
                plain_number("1,25,000"),
                plain_number("4.50"),
                plain_number("0.5"),
                plain_number("0")
            ),
            (
                "7".into(),
                "125000".into(),
                "4.5".into(),
                "0.5".into(),
                "0".into()
            )
        );
    }
}
