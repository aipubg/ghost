//! Progressive tool discovery, schema sanitization, argument coercion, and
//! validation: keep the initial provider request compact while preserving
//! access restrictions, high accuracy, and zero-roundtrip auto-activation.
use super::provider::ToolSpec;
use anyhow::{bail, Result};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

pub const SEARCH: &str = "search_tools";
pub const MAX_ACTIVE: usize = 120;
// Every active tool's schema is sent with every model call, so this list stays small:
// the rest is one `search_tools` call away (and exact names auto-activate). What only some
// requests need (a GitHub install, a new skill) comes with the words that ask for it.
const CORE: &[&str] = &[
    "read_file",
    "write_file",
    "list_dir",
    "read_lines",
    "search_files",
    "replace_text",
    "edit_lines",
    "run_shell",
    "fetch_url",
    "web_search",
    "recall",
    "remember",
    "activate_skill",
    "read_skill_file",
    "ask_user_choice",
    "ask_user",
    "browser_navigate",
    "browser_snapshot",
    "browser_action",
    "browser_text",
    "desktop",
    "open",
    "app_launch",
    "focus_window",
    "list_windows",
    "see_screen",
    "schedule_task",
    "create_artifact",
    "spawn_agents",
];
/// CORE and what fits the first request best make this many.
const INITIAL_CAP: usize = 38;

pub fn search_spec() -> ToolSpec {
    ToolSpec {
        name: SEARCH.into(),
        description: "Find and activate additional tools by capability, server, or exact tool name. Search for MCP server/tool names, Windows automation, UIA, WebDriver, PTY terminal, workflows, memory, social publishing, tasks, processes, APIs or any capability not already listed. Returned tools become callable immediately.".into(),
        input_schema: json!({"type":"object", "properties":{"query":{"type":"string"}}, "required":["query"], "additionalProperties":false}),
    }
}

fn stem(word: &str) -> String {
    let w = word.to_lowercase();
    for suffix in [
        "tions", "tion", "ments", "ment", "ing", "ers", "ies", "ied", "es", "ed", "s",
    ] {
        if w.len() > suffix.len() + 3 && w.ends_with(suffix) {
            return w[..w.len() - suffix.len()].to_owned();
        }
    }
    w
}

fn expand_synonyms(term: &str) -> &'static [&'static str] {
    match term {
        "shell" | "terminal" | "bash" | "cmd" | "powershell" | "pty" => {
            &["shell", "pty", "terminal", "command"]
        }
        "browser" | "web" | "webpage" | "site" | "chrome" | "edge" => {
            &["browser", "web", "fetch", "url", "tab"]
        }
        "app" | "application" | "program" | "window" => {
            &["app", "window", "open", "launch", "close"]
        }
        "open" | "start" | "launch" | "run" => &["open", "launch", "start", "spawn"],
        "close" | "kill" | "stop" | "terminate" | "quit" | "exit" => {
            &["close", "stop", "kill", "cancel", "cleanup"]
        }
        "file" | "files" | "folder" | "dir" | "directory" => {
            &["file", "dir", "lines", "search", "edit", "replace"]
        }
        "memory" | "remember" | "recall" | "fact" | "facts" => {
            &["memory", "recall", "remember", "mem", "know"]
        }
        "task" | "tasks" | "cron" | "schedule" | "background" | "job" => {
            &["task", "schedule", "cron", "watch", "autopilot"]
        }
        "mcp" | "server" | "external" | "plugin" => &["mcp", "resource", "prompt"],
        "skill" | "skills" | "github" | "repo" | "repository" | "setup" | "install" => {
            &["skill", "github", "install", "create", "update", "activate"]
        }
        "volume" | "audio" | "sound" | "mute" | "speaker" => &["volume", "audio", "media", "sound"],
        "whatsapp" | "store" | "spotify" | "youtube" => {
            &["app", "open", "launch", "browser", "desktop"]
        }
        "agent" | "agents" | "subagent" | "subagents" | "parallel" | "swarm" | "offline"
        | "security" => &["spawn", "agents", "team", "agent", "memory"],
        "remind" | "reminder" | "alarm" => &["schedule"],
        "delete" | "remove" | "erase" => &["recycle", "forget", "cancel"],
        "rename" => &["move"],
        "picture" | "pictures" | "photo" | "photos" | "image" => {
            &["screenshot", "capture", "image"]
        }
        "price" | "prices" => &["watch", "monitor"],
        "music" | "song" | "songs" => &["media", "volume"],
        _ => &[],
    }
}

/// What users say, in both scripts, and what the tools call it. Devanagari is written without
/// nukta and with anusvara only; `tool_words` compares it that way.
const SAID: &[(&str, &str)] = &[
    ("awaz awaaz aawaz aawaaz आवाज", "volume audio"),
    ("kholo khol kholna खोलो खोल खोलना", "open launch"),
    ("band bandh बंद बन्द", "close stop"),
    ("chalao chalu shuru चलाओ चालू शुरू", "start play run"),
    ("roko rok रोको रोक", "stop pause"),
    ("gaana gana gaane गाना गाने गीत", "media music play"),
    ("likho likh likhna लिखो लिख लिखना", "write"),
    ("padho padh padhna पढो पढ पढना", "read"),
    (
        "dhundho dhundo dhoondho dhoondo khojo ढूंढो ढूंढ ढूंढना खोजो खोज खोजना",
        "search find",
    ),
    (
        "delete hatao hata mitao हटाओ हटा हटाना मिटाओ मिटा डिलीट",
        "delete recycle",
    ),
    ("bhejo bhej bhejna भेजो भेज भेजना", "send message"),
    ("मेल ईमेल", "email gmail"),
    ("sandesh मैसेज संदेश", "message send"),
    ("yaad याद", "remind remember recall schedule"),
    ("bhool bhul भूल", "forget"),
    ("alarm reminder अलार्म रिमाइंडर", "schedule remind"),
    ("स्क्रीन", "screen"),
    ("फाइल फाइलें", "file"),
    ("फोल्डर", "folder dir"),
    ("tasveer तस्वीर फोटो", "image screenshot"),
    ("khidki विंडो खिडकी", "window"),
    ("mausam मौसम barish baarish बारिश tapman तापमान", "weather"),
    ("khabar खबर खबरें समाचार", "web search"),
    ("कैलेंडर मीटिंग", "calendar event"),
    ("kaam काम टास्क", "task"),
    ("radd रद्द कैंसल", "cancel"),
    ("वेबसाइट साइट ब्राउजर", "browser web"),
    ("डाउनलोड", "download"),
    ("इंस्टॉल इंस्टाल", "install"),
    ("कॉपी", "copy"),
    ("क्लिपबोर्ड", "clipboard"),
    ("ram cpu battery processor बैटरी रैम", "system monitor"),
    (
        "slow hang dheema dhima धीमा स्लो हैंग",
        "system monitor process cleanup",
    ),
    ("banao bana banana banaye बनाओ बना बनाना", "create make"),
    ("badi bada bade बडी बडा बडे", "largest"),
    ("chhoti chhota chhote choti chota छोटी छोटा छोटे", "minimize"),
    ("प्रिंट", "print"),
    ("वीडियो", "video"),
    ("dekho dikhao dekh देखो दिखाओ देख", "see list"),
    ("daam keemat दाम कीमत", "price watch"),
    ("मेमोरी", "memory"),
    ("कमांड", "command shell"),
    ("क्लिक", "click mouse"),
    ("टाइप", "type keys"),
];

/// The words of a request as the tools use them.
fn tool_words(request: &str) -> Vec<String> {
    let plain = |w: &str| -> String {
        w.chars()
            .filter(|c| *c != '\u{093C}')
            .map(|c| match c {
                '\u{0958}' => 'क',
                '\u{0959}' => 'ख',
                '\u{095A}' => 'ग',
                '\u{095B}' => 'ज',
                '\u{095C}' => 'ड',
                '\u{095D}' => 'ढ',
                '\u{095E}' => 'फ',
                '\u{0901}' => '\u{0902}',
                c => c,
            })
            .collect()
    };
    let mut out: Vec<String> = Vec::new();
    for w in super::text::keywords(request) {
        let p = plain(&w);
        match SAID
            .iter()
            .find(|(forms, _)| forms.split(' ').any(|f| f == p))
        {
            Some((_, words)) => out.extend(words.split(' ').map(str::to_owned)),
            None => out.push(w),
        }
    }
    if out.is_empty() {
        out = split_identifier_tokens(request);
    }
    let mut seen = HashSet::new();
    out.retain(|w| seen.insert(w.clone()));
    out
}

fn split_identifier_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for ch in text.chars() {
        if !ch.is_alphanumeric() {
            if !cur.is_empty() {
                out.push(cur.to_lowercase());
                cur.clear();
            }
            prev_lower = false;
            continue;
        }
        if ch.is_uppercase() && prev_lower && !cur.is_empty() {
            out.push(cur.to_lowercase());
            cur.clear();
        }
        cur.push(ch);
        prev_lower = ch.is_lowercase();
    }
    if !cur.is_empty() {
        out.push(cur.to_lowercase());
    }
    out
}

fn tool_doc_tokens(tool: &ToolSpec) -> (Vec<String>, Vec<String>, Vec<String>) {
    // Strip "mcp_" prefix so IDF isn't diluted across all MCP tools.
    let raw_name = tool.name.strip_prefix("mcp_").unwrap_or(&tool.name);
    let name_toks = split_identifier_tokens(raw_name);
    let desc_toks = split_identifier_tokens(&tool.description);
    let mut prop_toks = Vec::new();
    if let Some(props) = tool
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
    {
        for (k, v) in props {
            prop_toks.extend(split_identifier_tokens(k));
            if let Some(d) = v.get("description").and_then(Value::as_str) {
                prop_toks.extend(split_identifier_tokens(d));
            }
        }
    }
    (name_toks, desc_toks, prop_toks)
}

fn ranked_with_priors<'a>(
    all: &'a [ToolSpec],
    query: &str,
    priors: Option<&HashMap<String, f64>>,
) -> Vec<&'a ToolSpec> {
    let q_lower = query.trim().to_lowercase();
    let raw_terms = tool_words(&q_lower);
    if raw_terms.is_empty() {
        return vec![];
    }

    // Build corpus document frequency for IDF weighting.
    let n_docs = all.len().max(1) as f64;
    let mut df: HashMap<String, usize> = HashMap::new();
    let docs: Vec<(Vec<String>, Vec<String>, Vec<String>, HashSet<String>)> = all
        .iter()
        .map(|t| {
            let (nt, dt, pt) = tool_doc_tokens(t);
            let mut uniq = HashSet::new();
            for tok in nt.iter().chain(dt.iter()).chain(pt.iter()) {
                uniq.insert(tok.clone());
                uniq.insert(stem(tok));
            }
            for tok in &uniq {
                *df.entry(tok.clone()).or_insert(0) += 1;
            }
            (nt, dt, pt, uniq)
        })
        .collect();

    let idf = |term: &str| -> f64 {
        let d = *df.get(term).unwrap_or(&0) as f64;
        ((n_docs - d + 0.5) / (d + 0.5) + 1.0).ln().max(0.1)
    };

    let mut matches: Vec<(f64, &'a ToolSpec)> = all
        .iter()
        .zip(docs.iter())
        .filter_map(|(tool, (nt, dt, pt, uniq))| {
            let name_lc = tool.name.to_lowercase();
            let desc_lc = tool.description.to_lowercase();
            if name_lc == q_lower {
                let prior = priors
                    .and_then(|p| p.get(&tool.name))
                    .copied()
                    .unwrap_or(0.0);
                return Some((1000.0 + prior * 20.0, tool));
            }

            let mut score = 0.0f64;
            let mut covered_raw = 0usize;
            let mut named = false;
            for raw in &raw_terms {
                let st = stem(raw);
                let w_idf = idf(raw).max(idf(&st));
                let mut hit = false;
                if name_lc == *raw {
                    score += 120.0;
                    hit = true;
                    named = true;
                } else if nt.iter().any(|x| x == raw || stem(x) == st) {
                    score += 16.0 * w_idf;
                    hit = true;
                    named = true;
                } else if name_lc.contains(raw.as_str()) {
                    score += 9.0 * w_idf;
                    hit = true;
                }
                if pt.iter().any(|x| x == raw || stem(x) == st) {
                    score += 4.5 * w_idf;
                    hit = true;
                }
                if dt.iter().any(|x| x == raw || stem(x) == st) || desc_lc.contains(raw.as_str()) {
                    score += 2.5 * w_idf;
                    hit = true;
                }
                if !hit {
                    for syn in expand_synonyms(raw) {
                        if uniq.contains(*syn) {
                            score += 1.5;
                            hit = true;
                            break;
                        }
                    }
                }
                if hit {
                    covered_raw += 1;
                }
            }

            // One word in common with a long request is chance, unless it is in the tool's name.
            // A share of the whole request cannot be asked for: no tool has half the words of a task.
            if raw_terms.len() >= 4 && covered_raw < 2 && !named {
                return None;
            }
            if score <= 0.0 {
                return None;
            }
            // Add bounded RL policy prior boost/penalty when available.
            if let Some(p) = priors.and_then(|m| m.get(&tool.name)) {
                score += p * 12.0;
            }
            Some((score, tool))
        })
        .collect();

    matches.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    matches.into_iter().map(|(_, t)| t).collect()
}

fn ranked<'a>(all: &'a [ToolSpec], query: &str) -> Vec<&'a ToolSpec> {
    ranked_with_priors(all, query, None)
}

/// The tools that fit what was said, best first. Ghost's inner workings (`ghost_…`) come after
/// the tools for the user's own things: their long descriptions have a word of everything.
pub fn fitting<'a>(all: &'a [ToolSpec], said: &str) -> Vec<&'a ToolSpec> {
    let (inner, own): (Vec<_>, Vec<_>) = ranked_with_priors(all, said, None)
        .into_iter()
        .partition(|t| t.name.starts_with("ghost_"));
    own.into_iter().chain(inner).collect()
}

#[cfg(test)]
pub fn initial(all: &[ToolSpec], request: &str) -> Vec<ToolSpec> {
    initial_with_priors(all, request, None)
}

pub fn initial_with_priors(
    all: &[ToolSpec],
    request: &str,
    priors: Option<&HashMap<String, f64>>,
) -> Vec<ToolSpec> {
    if all.is_empty() {
        return vec![];
    }
    let mut out = vec![search_spec()];
    for name in CORE {
        if let Some(tool) = all.iter().find(|t| t.name == *name) {
            out.push(tool.clone());
        }
    }
    // The long tail of `ghost_…` tools shares words with everything: past the best two they
    // come after the plain ones.
    let mut fit: Vec<&ToolSpec> = ranked_with_priors(all, request, priors);
    let best = fit.len().min(2);
    fit[best..].sort_by_key(|t| t.name.starts_with("ghost_"));
    for tool in fit {
        if out.len() >= INITIAL_CAP {
            break;
        }
        if !out.iter().any(|t| t.name == tool.name) {
            out.push(tool.clone());
        }
    }
    // Also surface any top-RL-prior tools (score > 0.2) that fit under the cap.
    if let Some(p) = priors {
        let mut boosted: Vec<(&ToolSpec, f64)> = all
            .iter()
            .filter_map(|t| p.get(&t.name).copied().filter(|&v| v > 0.2).map(|v| (t, v)))
            .collect();
        boosted.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (tool, _) in boosted {
            if out.len() >= INITIAL_CAP + 6 {
                break;
            }
            if !out.iter().any(|t| t.name == tool.name) {
                out.push(tool.clone());
            }
        }
    }
    out
}

/// What every worker of the orchestrator starts with.
const WORKER_CORE: &[&str] = &[
    "read_file",
    "read_lines",
    "list_dir",
    "search_files",
    "web_search",
    "fetch_url",
];
/// A worker that may act: commands, files and the browser.
const WORKER_ACTS: &[&str] = &[
    "run_shell",
    "run_python",
    "write_file",
    "replace_text",
    "browser_navigate",
    "browser_snapshot",
    "browser_action",
    "browser_text",
    "see_screen",
    "activate_skill",
];
/// Only when the job is about the desktop: these schemas are the largest there are.
const WORKER_DESKTOP: &[&str] = &[
    "desktop",
    "app_launch",
    "focus_window",
    "list_windows",
    "open",
];

/// The tools a worker starts with. Few on purpose: a small model picks the right one out of
/// twenty far more often than out of fifty, and every schema is paid for in every call.
/// The rest stay reachable by name or through `search_tools`.
pub fn for_worker(
    all: &[ToolSpec],
    task: &str,
    priors: Option<&HashMap<String, f64>>,
    may_act: bool,
) -> Vec<ToolSpec> {
    if all.is_empty() {
        return vec![];
    }
    let words = split_identifier_tokens(&task.to_lowercase());
    let desktop = [
        "app",
        "apps",
        "application",
        "desktop",
        "window",
        "screen",
        "mouse",
        "keyboard",
        "launch",
        "notepad",
        "excel",
        "taskbar",
        "dialog",
    ]
    .iter()
    .any(|w| words.iter().any(|x| x == w));
    let mut names: Vec<&str> = WORKER_CORE.to_vec();
    if may_act {
        names.extend(WORKER_ACTS);
        if desktop {
            names.extend(WORKER_DESKTOP);
        }
    }
    let mut out = vec![search_spec()];
    for name in &names {
        if let Some(tool) = all.iter().find(|t| t.name == *name) {
            out.push(tool.clone());
        }
    }
    // Things only a conversation with the user needs.
    const NOT_FOR_WORKERS: &[&str] = &[
        "spawn_agents",
        "schedule_task",
        "list_tasks",
        "cancel_task",
        "ask_user",
        "ask_user_choice",
        "create_artifact",
        "update_artifact",
        "skill_create",
        "skill_update",
        "ghost_install_github",
        "remember",
        "forget",
        "team_run",
        "orchestration_resume",
        "autopilot_start",
        "desktop_notification",
    ];
    let room = out.len() + if may_act { 6 } else { 5 };
    for tool in ranked_with_priors(all, task, priors) {
        if out.len() >= room {
            break;
        }
        if !NOT_FOR_WORKERS.contains(&tool.name.as_str())
            && !out.iter().any(|t| t.name == tool.name)
        {
            out.push(tool.clone());
        }
    }
    out
}

#[cfg(test)]
pub fn activate(all: &[ToolSpec], active: &mut Vec<ToolSpec>, input: &Value) -> Result<String> {
    activate_with_priors(all, active, input, None)
}

pub fn activate_with_priors(
    all: &[ToolSpec],
    active: &mut Vec<ToolSpec>,
    input: &Value,
    priors: Option<&HashMap<String, f64>>,
) -> Result<String> {
    let query = input["query"]
        .as_str()
        .filter(|q| !q.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("query must be a non-empty string"))?;
    let found: Vec<_> = ranked_with_priors(all, query, priors)
        .into_iter()
        .take(10)
        .collect();
    if found.is_empty() {
        return Ok("No matching registered tools. Try a broader capability keyword or exact tool name. External MCP services must be configured and connected first.".into());
    }
    let names: Vec<_> = found.iter().map(|t| t.name.as_str()).collect();
    for tool in &found {
        if active.iter().any(|t| t.name == tool.name) {
            continue;
        }
        if active.len() >= MAX_ACTIVE {
            let index = active
                .iter()
                .position(|t| {
                    t.name != SEARCH
                        && !CORE.contains(&t.name.as_str())
                        && !names.contains(&t.name.as_str())
                })
                .ok_or_else(|| anyhow::anyhow!("Active tool capacity reached"))?;
            active.remove(index);
        }
        active.push((*tool).clone());
    }
    Ok(found
        .iter()
        .map(|t| format!("{}: {}", t.name, t.description))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Normalize a raw/hallucinated tool name (strip XML leakage, `_tool` suffix, camelCase/dashes).
pub fn normalize_tool_name(raw: &str) -> String {
    let mut s = raw.trim();
    // Strip leaked XML attribute fragments like `terminal" parameter="command`
    if let Some((head, _)) = s.split_once(['"', '<', '\n', ' ']) {
        s = head;
    }
    let mut out = String::new();
    let mut prev_lower = false;
    for ch in s.chars() {
        if ch == '-' || ch == '.' || ch == '/' {
            out.push('_');
            prev_lower = false;
        } else if ch.is_uppercase() {
            if prev_lower {
                out.push('_');
            }
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_lower = false;
        } else {
            out.push(ch);
            prev_lower = ch.is_lowercase();
        }
    }
    for _ in 0..2 {
        if let Some(stripped) = out.strip_suffix("_tool") {
            out = stripped.to_owned();
        }
    }
    match out.as_str() {
        // Clicking, typing and keys in other apps: one tool, `desktop`.
        "press_key" | "key_press" | "hotkey" | "keyboard_shortcut" | "type" | "type_text"
        | "input_text" | "click" | "click_at" | "left_click" | "desktop_click"
        | "desktop_invoke" | "uia_action" | "find_element" | "uia_find" | "read_window"
        | "ui_tree" => "desktop".into(),
        "open_app" | "launch_app" | "start_app" | "run_app" => "app_launch".into(),
        "close_app" | "kill_app" | "quit_app" => "app_close".into(),
        "set_volume" | "volume" | "audio_volume" | "mute_volume" => "system_volume".into(),
        "open_url" | "goto_url" | "navigate" | "browser_open" => "browser_navigate".into(),
        "screenshot" | "take_screenshot" => "screen_capture".into(),
        "browser_click" | "browser_type" | "browser_fill" => "browser_action".into(),
        "find_window" => "focus_window".into(),
        "pty" => "pty_terminal".into(),
        "skill_view" => "read_skill_file".into(),
        // What other programs call these.
        "read" | "cat" | "view_file" | "open_file" | "file_read" | "read_document" | "read_pdf" => {
            "read_file".into()
        }
        "write" | "create_file" | "save_file" | "file_write" | "create_document" => {
            "write_file".into()
        }
        "edit_file" | "str_replace" | "str_replace_editor" | "replace_in_file" | "edit" => {
            "replace_text".into()
        }
        "ls" | "list_files" | "list_directory" | "list_folder" | "dir" => "list_dir".into(),
        "grep" | "search_in_files" | "find_in_files" | "find_files" | "find_file" | "glob"
        | "file_search" => "search_files".into(),
        "delete_file" | "remove_file" | "delete_path" | "rm" => "recycle_path".into(),
        "mkdir" | "create_folder" | "create_directory" => "make_folder".into(),
        "rename" | "rename_file" | "move_file" | "mv" => "move_path".into(),
        "copy_file" | "cp" => "copy_path".into(),
        // `terminal(command=…)` runs one command, as in Hermes and OpenHands; a PTY session is `pty`.
        "bash" | "shell" | "powershell" | "cmd" | "exec" | "execute_command" | "run_command"
        | "execute_shell" | "terminal" => "run_shell".into(),
        "python" | "run_code" | "execute_python" | "python_runner" | "code_interpreter"
        | "execute_code" => "run_python".into(),
        "search" | "websearch" | "search_web" | "google" | "google_search" | "internet_search" => {
            "web_search".into()
        }
        "fetch" | "web_fetch" | "fetch_page" | "read_url" | "get_page" | "visit_page"
        | "http_get" | "web_extract" => "fetch_url".into(),
        "snapshot" | "page_snapshot" | "browser_get_snapshot" => "browser_snapshot".into(),
        "browser_press"
        | "browser_press_key"
        | "browser_select"
        | "browser_select_option"
        | "browser_scroll"
        | "browser_hover"
        | "browser_check"
        | "browser_double_click"
        | "browser_dblclick"
        | "browser_type_text" => "browser_action".into(),
        "browser_goto" | "browser_go_to" | "browser_visit" => "browser_navigate".into(),
        _ => out,
    }
}

/// Resolve a tool call against `active` first, then `all` (auto-activating valid
/// registered tools with exact or normalized names to save a round-trip).
/// Returns `Ok(ToolSpec)` if resolved, or `Err(helpful_suggestions)` if unknown.
pub fn resolve_and_activate(
    all: &[ToolSpec],
    active: &mut Vec<ToolSpec>,
    raw_name: &str,
) -> std::result::Result<ToolSpec, String> {
    if let Some(t) = active.iter().find(|t| t.name == raw_name) {
        return Ok(t.clone());
    }
    let norm = normalize_tool_name(raw_name);
    if let Some(t) = active
        .iter()
        .find(|t| t.name == norm || t.name.eq_ignore_ascii_case(raw_name.trim()))
    {
        return Ok(t.clone());
    }
    // Auto-activate from full registered catalog (`all`) if it exists and is permitted.
    let found = all
        .iter()
        .find(|t| t.name == raw_name)
        .or_else(|| {
            all.iter()
                .find(|t| t.name == norm || t.name.eq_ignore_ascii_case(raw_name.trim()))
        })
        .cloned();
    if let Some(tool) = found {
        if !active.iter().any(|t| t.name == tool.name) {
            if active.len() >= MAX_ACTIVE {
                if let Some(idx) = active
                    .iter()
                    .position(|t| t.name != SEARCH && !CORE.contains(&t.name.as_str()))
                {
                    active.remove(idx);
                }
            }
            active.push(tool.clone());
        }
        return Ok(tool);
    }

    // Build fuzzy suggestions to help the model self-correct immediately.
    let suggestions = ranked(all, &norm.replace('_', " "))
        .into_iter()
        .take(4)
        .map(|t| t.name.as_str())
        .collect::<Vec<_>>();
    if suggestions.is_empty() {
        Err(format!(
            "Tool '{raw_name}' is not registered. Call search_tools with a capability keyword to discover valid tools."
        ))
    } else {
        Err(format!(
            "Tool '{raw_name}' does not exist. Did you mean: {}? Or call search_tools to find the right tool.",
            suggestions.join(", ")
        ))
    }
}

/// What a tool takes, in one line.
fn takes(tool: &ToolSpec) -> String {
    let Some(props) = tool.input_schema["properties"]
        .as_object()
        .filter(|p| !p.is_empty())
    else {
        return "nothing".into();
    };
    let required: Vec<&str> = tool.input_schema["required"]
        .as_array()
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut names: Vec<String> = props
        .iter()
        .map(|(k, v)| {
            let options: Vec<&str> = v["enum"]
                .as_array()
                .map(|e| e.iter().filter_map(Value::as_str).take(14).collect())
                .unwrap_or_default();
            let what = if options.is_empty() {
                v["type"].as_str().unwrap_or("any").to_owned()
            } else {
                options.join("/")
            };
            format!(
                "{k}{} ({what})",
                if required.contains(&k.as_str()) {
                    "*"
                } else {
                    ""
                }
            )
        })
        .collect();
    names.sort_by_key(|n| !n.contains('*'));
    names.join(", ")
}

/// Arguments a tool does not know. They change nothing, and a model that is not told believes they did.
pub fn unknown_arguments(tool: &ToolSpec, input: &Value) -> Option<String> {
    let props = tool.input_schema["properties"]
        .as_object()
        .filter(|p| !p.is_empty())?;
    let odd: Vec<&str> = input
        .as_object()?
        .keys()
        .map(String::as_str)
        .filter(|k| !props.contains_key(*k))
        .collect();
    if odd.is_empty()
        || tool.name.starts_with("mcp_")
        || tool.input_schema["additionalProperties"] == true
    {
        return None;
    }
    Some(format!(
        "Note: `{}` does not know {}; it was ignored. It takes: {}.",
        tool.name,
        odd.iter()
            .map(|k| format!("`{k}`"))
            .collect::<Vec<_>>()
            .join(", "),
        takes(tool)
    ))
}

/// The tool and arguments meant by a call that does not go through a conversation of its own
/// (Gemini Live). `one_for_many`: the arguments come from a schema shared by several tools, so
/// what this one does not take is left out instead of refused.
pub fn call_for(
    all: &[ToolSpec],
    said: &str,
    args: Value,
    one_for_many: bool,
) -> std::result::Result<(String, Value), String> {
    let mut active = Vec::new();
    let spec = resolve_and_activate(all, &mut active, said)?;
    let args = implied_arguments(said, &spec.name, args);
    let mut args = coerce_arguments(&spec.input_schema, &args);
    if let (true, Some(map), Some(props)) = (
        one_for_many,
        args.as_object_mut(),
        spec.input_schema["properties"].as_object(),
    ) {
        map.retain(|k, _| props.contains_key(k));
    }
    match validate(&spec.input_schema, &args) {
        Ok(()) => Ok((spec.name.clone(), args)),
        Err(e) => Err(format!(
            "Invalid arguments for {}: {e}. Nothing was executed. It takes (* = needed): {}.",
            spec.name,
            takes(&spec)
        )),
    }
}

/// Tools for what someone wants to do, with what they take: for Gemini, which has only a few of them by heart.
pub fn lookup(all: &[ToolSpec], query: &str) -> String {
    let found: Vec<String> = ranked(all, query)
        .into_iter()
        .take(7)
        .map(|t| {
            format!(
                "{}: {} Takes (* = needed): {}.",
                t.name,
                super::text::preview(&t.description, 170),
                takes(t)
            )
        })
        .collect();
    if found.is_empty() {
        return "No tool for that. Say it in other words, in English.".into();
    }
    found.join("\n")
}

/// Coerce minor LLM type-encoding slips (e.g. `"42"` -> `42`, `"true"` -> `true`,
/// JSON string inside object/array property, scalar -> `[scalar]` for array,
/// or accidental `{"arguments": {...}}` wrapper) without inventing missing fields.
pub fn coerce_arguments(schema: &Value, input: &Value) -> Value {
    if takes_nothing(schema) {
        return json!({});
    }
    let mut val = input.clone();
    // Unwrap accidental `{"arguments": {...}}` or `{"params": {...}}` if not a declared property.
    if let Some(obj) = val.as_object() {
        let props = schema.get("properties").and_then(Value::as_object);
        for wrapper in ["arguments", "params", "parameters", "args", "input"] {
            if obj.len() == 1
                && obj.contains_key(wrapper)
                && !props.is_some_and(|p| p.contains_key(wrapper))
            {
                if let Some(inner) = obj.get(wrapper).and_then(Value::as_object) {
                    val = Value::Object(inner.clone());
                    break;
                }
            }
        }
    }
    // Normalize well-known property aliases when schema expects standard names
    if let Some(map) = val.as_object_mut() {
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            let aliases: &[(&str, &[&str])] = &[
                ("kind", &["action", "operation"]),
                (
                    "ref",
                    &["element", "target", "target_id", "element_id", "ref_id"],
                ),
                ("key", &["key_combination", "hotkey", "combo"]),
                (
                    "query",
                    &[
                        "title",
                        "app_name",
                        "window_name",
                        "app",
                        "window",
                        "q",
                        "search",
                        "search_query",
                        "keywords",
                    ],
                ),
                ("keys", &["key"]),
                ("input", &["command", "data"]),
                ("index", &["element_index", "element_id", "id"]),
                ("text", &["value", "message"]),
                (
                    "path",
                    &[
                        "file_path",
                        "filepath",
                        "file",
                        "filename",
                        "file_name",
                        "folder",
                        "directory",
                        "dir",
                        "folder_path",
                        "directory_path",
                    ],
                ),
                ("from", &["source", "src", "from_path", "source_path"]),
                (
                    "to",
                    &[
                        "destination",
                        "dest",
                        "dst",
                        "to_path",
                        "destination_path",
                        "target_path",
                        "new_path",
                    ],
                ),
                (
                    "content",
                    &[
                        "contents",
                        "file_content",
                        "file_text",
                        "body",
                        "text",
                        "data",
                    ],
                ),
                (
                    "find",
                    &["old", "old_text", "old_string", "old_str", "search"],
                ),
                (
                    "replace",
                    &["new", "new_text", "new_string", "new_str", "replacement"],
                ),
                (
                    "replacement",
                    &["new", "new_text", "new_string", "content", "text"],
                ),
                ("start", &["start_line", "line", "line_number", "from_line"]),
                ("end", &["end_line", "to_line"]),
                ("command", &["cmd", "script", "code"]),
                ("code", &["script", "source", "python"]),
                // `urls: [..]` is how Hermes' web_extract takes its page.
                ("url", &["link", "address", "href", "uri", "urls"]),
                ("pattern", &["query", "search", "text"]),
                ("selector", &["css", "css_selector"]),
                ("target", &["path", "url", "file", "app"]),
                ("timeout_secs", &["timeout", "timeout_seconds"]),
                ("prompt", &["task", "instruction", "message"]),
            ];
            for (target_prop, sources) in aliases {
                if props.contains_key(*target_prop) && !map.contains_key(*target_prop) {
                    for source in *sources {
                        // What the tool itself calls `value` or `title` means just that.
                        if props.contains_key(*source) {
                            continue;
                        }
                        if let Some(src_val) = map.remove(*source) {
                            map.insert((*target_prop).to_string(), src_val);
                            break;
                        }
                    }
                }
            }
        }
    }
    // "scroll_down" is scroll, downwards.
    if let (Some(props), Some(map)) = (
        schema.get("properties").and_then(Value::as_object),
        val.as_object_mut(),
    ) {
        for key in ["kind", "action"] {
            let options = props.get(key).and_then(|p| p["enum"].as_array());
            let said = map
                .get(key)
                .and_then(Value::as_str)
                .map(squeezed)
                .unwrap_or_default();
            let way = said
                .strip_prefix("scroll")
                .filter(|w| matches!(*w, "down" | "up" | "left" | "right" | "top" | "bottom"))
                .map(str::to_owned);
            if let (Some(options), Some(way)) = (options, way) {
                if props.contains_key("direction") && options.contains(&json!("scroll")) {
                    map.insert(key.into(), json!("scroll"));
                    map.entry("direction").or_insert(json!(way));
                }
            }
        }
    }
    coerce_value(schema, val)
}

/// A tool called by the name of one of its actions ("browser_click") has said which action.
pub fn implied_arguments(said: &str, tool: &str, mut input: Value) -> Value {
    if tool == "browser_action" && said != tool {
        let kind = match normalize_tool_name(said).as_str() {
            "browser_action" => said.to_lowercase(),
            other => other.to_owned(),
        };
        let kind = [
            "dblclick",
            "double_click",
            "click",
            "hover",
            "fill",
            "type",
            "press",
            "select",
            "uncheck",
            "check",
            "focus",
            "scroll",
        ]
        .into_iter()
        .find(|k| squeezed(&kind).contains(&squeezed(k)));
        if let (Some(kind), Some(map)) = (kind, input.as_object_mut()) {
            if !map.contains_key("kind") && !map.contains_key("action") {
                map.insert(
                    "kind".into(),
                    json!(if kind == "double_click" {
                        "dblclick"
                    } else {
                        kind
                    }),
                );
            }
        }
    }
    input
}

fn squeezed(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The allowed value a model meant: other case, other separators, or another usual word for it.
fn closest_option(options: &[Value], said: &str) -> Option<Value> {
    let word = squeezed(said);
    let by = |w: &str| {
        options
            .iter()
            .find(|o| o.as_str().is_some_and(|o| squeezed(o) == w))
            .cloned()
    };
    by(&word).or_else(|| {
        let meant = match word.as_str() {
            "doubleclick" => "dblclick",
            "dblclick" => "doubleclick",
            "tap" | "leftclick" => "click",
            "input" | "typetext" | "entertext" | "write" => "type",
            "settext" | "setvalue" => "fill",
            "presskey" | "keypress" | "pressenter" | "keyboard" => "press",
            "hotkey" | "shortcut" | "keys" => "key",
            "selectoption" | "choose" | "pick" => "select",
            "mouseover" => "hover",
            "movemouse" | "mousemove" => "move",
            "tick" => "check",
            "untick" => "uncheck",
            "md" => "markdown",
            "changed" | "changes" | "anychange" => "change",
            "contain" | "includes" => "contains",
            "price" | "pricedrop" | "below" => "pricebelow",
            _ => return None,
        };
        by(meant)
    })
}

/// A list given as one string.
fn list_from(key: &str, said: &str, items: Option<&Value>) -> Value {
    let said = said.trim();
    let parts: Vec<&str> = if key == "press" {
        // Each chord is one press: "ctrl+s enter".
        said.split([' ', ',', '\n']).collect()
    } else if key == "keys" && said.contains('+') && !said.contains([' ', ',']) {
        said.split('+').collect()
    } else if said.contains('\n') {
        said.lines().collect()
    } else if said.contains(',')
        && !said.contains(['{', '(', '['])
        && !matches!(
            key,
            "args" | "milestones" | "options" | "steps" | "details" | "order"
        )
        && said
            .split(',')
            .all(|p| p.trim().chars().count() <= 60 && p.split_whitespace().count() <= 4)
    {
        said.split(',').collect()
    } else {
        vec![said]
    };
    Value::Array(
        parts
            .into_iter()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| {
                let v = Value::String(p.to_owned());
                items.map_or(v.clone(), |it| coerce_value(it, v))
            })
            .collect(),
    )
}

fn schema_accepts(schema: &Value, kind: &str) -> bool {
    match &schema["type"] {
        Value::String(k) => k == kind,
        Value::Array(arr) => arr.iter().filter_map(Value::as_str).any(|k| k == kind),
        _ => false,
    }
}

fn coerce_value(schema: &Value, value: Value) -> Value {
    coerce_named("", schema, value)
}

fn coerce_named(key: &str, schema: &Value, value: Value) -> Value {
    // Handle stringified JSON / scalars when schema expects a specific non-string type.
    if let Value::String(ref s) = value {
        let trimmed = s.trim();
        if (schema_accepts(schema, "object") && trimmed.starts_with('{'))
            || (schema_accepts(schema, "array") && trimmed.starts_with('['))
        {
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                return coerce_value(schema, parsed);
            }
        }
        if schema_accepts(schema, "boolean") && !schema_accepts(schema, "string") {
            match trimmed.to_lowercase().as_str() {
                "true" | "yes" | "on" | "1" => return Value::Bool(true),
                "false" | "no" | "off" | "0" => return Value::Bool(false),
                _ => {}
            }
        }
        if schema_accepts(schema, "integer") && !schema_accepts(schema, "string") {
            if let Ok(n) = trimmed.parse::<i64>() {
                return json!(n);
            }
            if let Some(n) = trimmed
                .parse::<f64>()
                .ok()
                .filter(|n| n.fract() == 0.0 && n.abs() < 9e15)
            {
                return json!(n as i64);
            }
        }
        if schema_accepts(schema, "number") && !schema_accepts(schema, "string") {
            if let Ok(f) = trimmed.parse::<f64>() {
                if f.is_finite() {
                    return json!(f);
                }
            }
        }
        if schema_accepts(schema, "null") && !schema_accepts(schema, "string") && trimmed == "null"
        {
            return Value::Null;
        }
        if schema_accepts(schema, "array")
            && !schema_accepts(schema, "string")
            && !trimmed.is_empty()
        {
            return list_from(key, trimmed, schema.get("items"));
        }
        if let Some(options) = schema["enum"].as_array() {
            if !options.contains(&value) {
                if let Some(matched) = closest_option(options, trimmed) {
                    return matched;
                }
            }
        }
        return value;
    }

    // A number, a list or an object where words are wanted: the words for it.
    if schema_accepts(schema, "string") {
        match &value {
            Value::Number(n)
                if !schema_accepts(schema, "number") && !schema_accepts(schema, "integer") =>
            {
                return Value::String(n.to_string())
            }
            Value::Bool(b) if !schema_accepts(schema, "boolean") => {
                return Value::String(b.to_string())
            }
            Value::Array(a) if !schema_accepts(schema, "array") => {
                if a.iter().all(Value::is_string) {
                    let parts: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                    let between = if matches!(
                        key,
                        "content"
                            | "text"
                            | "command"
                            | "code"
                            | "body"
                            | "replacement"
                            | "find"
                            | "replace"
                            | "value"
                    ) {
                        "\n"
                    } else {
                        " "
                    };
                    return Value::String(parts.join(between));
                }
                return Value::String(serde_json::to_string_pretty(&value).unwrap_or_default());
            }
            Value::Object(_) if !schema_accepts(schema, "object") => {
                return Value::String(serde_json::to_string_pretty(&value).unwrap_or_default())
            }
            _ => {}
        }
    }
    if let Value::Number(n) = &value {
        if schema_accepts(schema, "integer") && !schema_accepts(schema, "number") && n.is_f64() {
            if let Some(v) = n.as_f64().filter(|v| v.fract() == 0.0 && v.abs() < 9e15) {
                return json!(v as i64);
            }
        }
        if schema_accepts(schema, "boolean")
            && !schema_accepts(schema, "integer")
            && !schema_accepts(schema, "number")
        {
            match n.as_i64() {
                Some(0) => return Value::Bool(false),
                Some(1) => return Value::Bool(true),
                _ => {}
            }
        }
    }
    match value {
        Value::Object(mut map) => {
            if let Some(props) = schema.get("properties").and_then(Value::as_object) {
                // "Not given" is often written as null.
                let required: Vec<&str> = schema["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                map.retain(|k, v| {
                    !v.is_null()
                        || required.contains(&k.as_str())
                        || props
                            .get(k)
                            .is_none_or(|p| schema_accepts(p, "null") || p.get("type").is_none())
                });
                for (k, v) in map.iter_mut() {
                    if let Some(child_schema) = props.get(k) {
                        let taken = std::mem::take(v);
                        *v = coerce_named(k, child_schema, taken);
                    }
                }
            }
            Value::Object(map)
        }
        Value::Array(arr) => {
            if schema.get("items").is_some_and(Value::is_object) {
                let item_schema = &schema["items"];
                Value::Array(
                    arr.into_iter()
                        .map(|item| coerce_value(item_schema, item))
                        .collect(),
                )
            } else {
                Value::Array(arr)
            }
        }
        other => other,
    }
}

/// The schema as a model gets it. Small models often break the format of a call that takes no
/// arguments at all; one short word to write keeps them in it. `coerce_arguments` drops it again.
pub fn schema_for_model(schema: &Value) -> Value {
    let mut out = sanitize_schema(schema);
    if takes_nothing(schema) {
        out["properties"] =
            json!({ "reason": { "type": "string", "description": "why, in a few words" } });
        out["required"] = json!(["reason"]);
    }
    out
}

fn takes_nothing(schema: &Value) -> bool {
    schema["type"] == "object"
        && schema["properties"].as_object().is_some_and(Map::is_empty)
        && schema["additionalProperties"] != true
}

/// Sanitize JSON Schema for strict OpenAI-compatible / NIM / Ollama / Gemini endpoints.
pub fn sanitize_schema(schema: &Value) -> Value {
    let Value::Object(map) = schema else {
        return json!({ "type": "object", "properties": {} });
    };
    let mut out = Map::new();
    for (k, v) in map {
        match k.as_str() {
            "$schema" | "$id" | "examples" | "$comment" => {}
            "properties" => {
                if let Some(props) = v.as_object() {
                    let clean: Map<String, Value> = props
                        .iter()
                        .map(|(pk, pv)| (pk.clone(), sanitize_prop(pv)))
                        .collect();
                    out.insert(k.clone(), Value::Object(clean));
                }
            }
            "required" => {
                if let Some(req) = v.as_array() {
                    let prop_keys: HashSet<&str> = map
                        .get("properties")
                        .and_then(Value::as_object)
                        .map(|p| p.keys().map(String::as_str).collect())
                        .unwrap_or_default();
                    let filtered: Vec<Value> = req
                        .iter()
                        .filter(|r| {
                            r.as_str().is_some_and(|name| {
                                prop_keys.is_empty() || prop_keys.contains(name)
                            })
                        })
                        .cloned()
                        .collect();
                    if !filtered.is_empty() {
                        out.insert(k.clone(), Value::Array(filtered));
                    }
                }
            }
            "items" => {
                out.insert(k.clone(), sanitize_prop(v));
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    if !out.contains_key("type") {
        out.insert("type".into(), json!("object"));
    }
    if out.get("type").and_then(Value::as_str) == Some("object") && !out.contains_key("properties")
    {
        out.insert("properties".into(), json!({}));
    }
    Value::Object(out)
}

fn sanitize_prop(schema: &Value) -> Value {
    let Value::Object(map) = schema else {
        return json!({ "type": "string" });
    };
    let mut out = Map::new();
    for (k, v) in map {
        match k.as_str() {
            "$schema" | "$id" | "examples" | "$comment" => {}
            "type" => {
                if let Some(arr) = v.as_array() {
                    let non_null: Vec<&str> = arr
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|t| *t != "null")
                        .collect();
                    if non_null.len() == 1 {
                        out.insert("type".into(), json!(non_null[0]));
                    } else if !non_null.is_empty() {
                        out.insert("type".into(), json!(non_null[0]));
                    } else {
                        out.insert("type".into(), json!("string"));
                    }
                } else {
                    out.insert(k.clone(), v.clone());
                }
            }
            "properties" => {
                if let Some(props) = v.as_object() {
                    let clean: Map<String, Value> = props
                        .iter()
                        .map(|(pk, pv)| (pk.clone(), sanitize_prop(pv)))
                        .collect();
                    out.insert(k.clone(), Value::Object(clean));
                }
            }
            "items" => {
                out.insert(k.clone(), sanitize_prop(v));
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    if out.get("type").and_then(Value::as_str) == Some("array") && !out.contains_key("items") {
        out.insert("items".into(), json!({ "type": "string" }));
    }
    Value::Object(out)
}

/// Basic execution-boundary checks; the actual tool remains responsible for
/// domain-specific constraints. Never turn malformed input into default actions.
pub fn validate(schema: &Value, input: &Value) -> Result<()> {
    if !input.is_object() {
        bail!("Tool arguments must be a JSON object");
    }
    validate_value(schema, input, "arguments", 0)
}

fn validate_value(schema: &Value, value: &Value, path: &str, depth: usize) -> Result<()> {
    if depth > 32 {
        bail!("Tool arguments are nested too deeply");
    }
    let accepts = |kind: &str| match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        "null" => value.is_null(),
        _ => true,
    };
    let valid = match &schema["type"] {
        Value::String(kind) => accepts(kind),
        Value::Array(types) => types.iter().filter_map(Value::as_str).any(accepts),
        _ => true,
    };
    if !valid {
        bail!("{path} has the wrong type; expected {}", schema["type"]);
    }
    if let Some(options) = schema["enum"].as_array() {
        if !options.contains(value) {
            let allowed: Vec<String> = options.iter().map(|v| v.to_string()).collect();
            bail!("{path} must match one of: {}", allowed.join(", "));
        }
    }
    if let Some(object) = value.as_object() {
        if let Some(required) = schema["required"].as_array() {
            for key in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(key) {
                    bail!("{path}.{key} is required");
                }
            }
        }
        for (key, value) in object {
            if let Some(child) = schema["properties"].get(key) {
                validate_value(child, value, &format!("{path}.{key}"), depth + 1)?;
            } else if schema["additionalProperties"] == false {
                bail!("{path}.{key} is not a declared argument");
            }
        }
    }
    if let Some(items) = value.as_array() {
        if schema["items"].is_object() {
            for (i, item) in items.iter().enumerate() {
                validate_value(&schema["items"], item, &format!("{path}[{i}]"), depth + 1)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_understood_outside_a_conversation() {
        let tool = |name: &str, schema: Value| ToolSpec {
            name: name.into(),
            description: "Act on the page like a person".into(),
            input_schema: schema,
        };
        let all = vec![
            tool(
                "browser_action",
                json!({"type":"object","properties":{"kind":{"type":"string","enum":["click","fill"]},"ref":{"type":"string"},"text":{"type":"string"}},"required":["kind"]}),
            ),
            tool(
                "browser_navigate",
                json!({"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}),
            ),
        ];
        // "click" is an action of the page tool, and the shared schema's other fields do not disturb it.
        let (name, args) = call_for(
            &all,
            "browser_click",
            json!({"ref":"e4","ms":0,"url":""}),
            true,
        )
        .unwrap();
        assert_eq!(
            (name.as_str(), args),
            ("browser_action", json!({"kind":"click","ref":"e4"}))
        );
        assert_eq!(
            call_for(&all, "browser_open", json!({"link":"x.com"}), true)
                .unwrap()
                .1,
            json!({"url":"x.com"})
        );
        let why = call_for(&all, "browser_navigate", json!({}), true).unwrap_err();
        assert!(
            why.contains("Nothing was executed") && why.contains("url* (string)"),
            "{why}"
        );
        assert!(call_for(&all, "browser_fly", json!({}), false)
            .unwrap_err()
            .contains("does not exist"));
        assert!(
            lookup(&all, "act on page").contains("kind* (click/fill)"),
            "{}",
            lookup(&all, "act on page")
        );
        let note = unknown_arguments(&all[1], &json!({"url":"x","wait":3})).unwrap();
        assert!(note.contains("`wait`") && note.contains("url* (string)"));
        assert!(unknown_arguments(&all[1], &json!({"url":"x"})).is_none());
    }
    #[test]
    fn all_tools_remain_reachable_with_bounded_payload() {
        let all: Vec<_> = (0..250)
            .map(|i| ToolSpec {
                name: format!("mcp_service_tool_{i}"),
                description: "external capability".into(),
                input_schema: json!({"type":"object"}),
            })
            .collect();
        let mut active = initial(&all, "external");
        assert!(active.len() <= 64);
        for tool in &all {
            activate(&all, &mut active, &json!({"query":tool.name})).unwrap();
            assert!(active.iter().any(|t| t.name == tool.name));
            assert!(active.len() <= MAX_ACTIVE);
        }
        assert!(initial(&[], "external").is_empty());
    }

    #[test]
    fn workers_start_with_few_tools_that_fit() {
        let tool = |n: &str| ToolSpec {
            name: n.into(),
            description: format!("{n} does things"),
            input_schema: json!({"type":"object"}),
        };
        let mut all: Vec<ToolSpec> = CORE.iter().map(|n| tool(n)).collect();
        all.extend((0..200).map(|i| tool(&format!("mcp_other_tool_{i}"))));
        let names = |v: Vec<ToolSpec>| v.into_iter().map(|t| t.name).collect::<Vec<_>>();
        let web = names(for_worker(
            &all,
            "Find five beginner programs and their links",
            None,
            true,
        ));
        assert!(
            web.len() <= 24
                && web.contains(&"browser_snapshot".to_owned())
                && !web.contains(&"desktop".to_owned()),
            "{web:?}"
        );
        assert!(!web.contains(&"spawn_agents".to_owned()) && !web.contains(&"remember".to_owned()));
        let app = names(for_worker(
            &all,
            "Open the Notepad app and type the text",
            None,
            true,
        ));
        assert!(app.contains(&"desktop".to_owned()));
        let read = names(for_worker(&all, "Read the file", None, false));
        assert!(
            read.len() <= 13 && !read.contains(&"run_shell".to_owned()),
            "{read:?}"
        );
    }

    #[test]
    fn hinglish_finds_the_tool_for_it() {
        let spec = |name: &str, says: &str| ToolSpec {
            name: name.into(),
            description: says.into(),
            input_schema: json!({"type":"object","properties":{}}),
        };
        let all = vec![
            spec("recycle_path", "Delete a file or folder by moving it to the Recycle Bin."),
            spec("make_folder", "Create a folder (and its parents)."),
            spec("index_folder", "Index a folder's text files so search_index can find passages in them later."),
            spec("system_monitor", "Real-time system resource tracking: CPU usage %, memory usage, disk."),
            spec("desktop", "Work any app's window: read its controls, click, fill, type and press keys. Music and video that is playing: pause or play on."),
            spec("ghost_hunt_note", "Delete, create, open, close or play any file, folder, music or window of a hunt."),
            spec("search_files", "Find files by name, newest or largest first"),
        ];
        // "Desktop" here is the folder, and the word also names the `desktop` tool, which every
        // conversation has anyway: the folder tool just has to be among the first.
        let found = fitting(&all, "naya folder banao Desktop par");
        assert!(
            found.iter().take(3).any(|t| t.name == "make_folder"),
            "{:?}",
            found.iter().map(|t| &t.name).collect::<Vec<_>>()
        );
        for (said, name) in [
            ("ye file delete karo", "recycle_path"),
            ("RAM kitni use ho rahi hai", "system_monitor"),
            ("gaana roko", "desktop"),
            ("Downloads ki sabse badi files", "search_files"),
            ("नया फोल्डर बनाओ", "make_folder"),
        ] {
            let found = fitting(&all, said);
            assert_eq!(found.first().map(|t| t.name.as_str()), Some(name), "{said}");
        }
    }

    #[test]
    fn invalid_arguments_are_rejected() {
        let schema = json!({"type":"object","required":["action"],"properties":{"action":{"type":"string","enum":["read"]},"ids":{"type":"array","items":{"type":"integer"}}},"additionalProperties":false});
        for bad in [
            json!({}),
            json!({"action":"delete"}),
            json!({"action":"read","ids":["1"]}),
            json!({"action":"read","extra":true}),
            json!(null),
        ] {
            assert!(validate(&schema, &bad).is_err());
        }
        validate(&schema, &json!({"action":"read","ids":[1]})).unwrap();
    }

    #[test]
    fn coerces_stringified_scalars_and_auto_activates() {
        let schema = json!({
            "type": "object",
            "required": ["count", "flag"],
            "properties": {
                "count": { "type": "integer" },
                "flag": { "type": "boolean" },
                "tags": { "type": "array", "items": { "type": "string" } }
            },
            "additionalProperties": false
        });
        let raw = json!({ "arguments": { "count": "42", "flag": "true", "tags": "rust" } });
        let coerced = coerce_arguments(&schema, &raw);
        validate(&schema, &coerced).unwrap();
        assert_eq!(coerced["count"], 42);
        assert_eq!(coerced["flag"], true);
        assert_eq!(coerced["tags"], json!(["rust"]));

        // web_extract(urls=[...]) reaches fetch_url as its one url.
        let fetch = json!({ "type": "object", "required": ["url"], "properties": { "url": { "type": "string" }, "find": { "type": "string" } } });
        let page = coerce_arguments(
            &fetch,
            &json!({ "urls": ["https://arxiv.org/abs/2402.03300"] }),
        );
        assert_eq!(page, json!({ "url": "https://arxiv.org/abs/2402.03300" }));

        let all = vec![ToolSpec {
            name: "ghost_claw_cron_list".into(),
            description: "List cron jobs".into(),
            input_schema: json!({"type":"object"}),
        }];
        let mut active = vec![search_spec()];
        let resolved = resolve_and_activate(&all, &mut active, "ghostClawCronListTool").unwrap();
        assert_eq!(resolved.name, "ghost_claw_cron_list");
        assert!(active.iter().any(|t| t.name == "ghost_claw_cron_list"));
        assert!(resolve_and_activate(&all, &mut active, "nonexistent_cron").is_err());

        // A call without arguments is asked for one word, which never reaches the tool.
        let none = json!({"type":"object","properties":{}});
        assert_eq!(schema_for_model(&none)["required"], json!(["reason"]));
        assert_eq!(
            coerce_arguments(&none, &json!({"reason":"to see them"})),
            json!({})
        );
        assert_eq!(coerce_arguments(&none, &json!("")), json!({}));
        let free = json!({"type":"object"});
        assert_eq!(coerce_arguments(&free, &json!({"x":1})), json!({"x":1}));
        assert!(schema_for_model(&free).get("required").is_none());
        // Nothing a tool declares itself is taken away from it.
        let page = json!({"type":"object","required":["kind"],"properties":{"kind":{"type":"string","enum":["click","dblclick","fill","press","scroll"]},"ref":{"type":"string"},
            "text":{"type":"string"},"value":{"type":"string"},"direction":{"type":"string"},"amount":{"type":"number"},"tabId":{"type":"string"}}});
        let c = |v: Value| coerce_arguments(&page, &v);
        assert_eq!(
            c(json!({"kind":"fill","ref":"e5","value":"hello"})),
            json!({"kind":"fill","ref":"e5","value":"hello"})
        );
        assert_eq!(
            c(json!({"action":"Double-Click","element":"e2","tabId":null})),
            json!({"kind":"dblclick","ref":"e2"})
        );
        assert_eq!(
            c(json!({"kind":"scroll_down","amount":"3"})),
            json!({"kind":"scroll","direction":"down","amount":3.0})
        );
        assert_eq!(
            c(json!({"kind":"press","text":5})),
            json!({"kind":"press","text":"5"})
        );
        assert_eq!(
            implied_arguments("browser_click", "browser_action", json!({"ref":"e1"})),
            json!({"ref":"e1","kind":"click"})
        );
        assert_eq!(
            implied_arguments("browser_double_click", "browser_action", json!({})),
            json!({"kind":"dblclick"})
        );
        assert_eq!(
            implied_arguments("browser_action", "browser_action", json!({"ref":"e1"})),
            json!({"ref":"e1"})
        );
        let win = json!({"type":"object","properties":{"action":{"type":"string"},"query":{"type":"string"},"title":{"type":"string"}}});
        assert_eq!(
            coerce_arguments(&win, &json!({"action":"find_title","title":"Notes"}))["title"],
            "Notes"
        );
        let keys = json!({"type":"object","properties":{"press":{"type":"array","items":{"type":"string"}},"keys":{"type":"array","items":{"type":"string"}},"to":{"type":"array","items":{"type":"string"}},
            "milestones":{"type":"array","items":{"type":"string"}},"region":{"type":"array","items":{"type":"integer"}},"globs":{"type":"array","items":{"type":"string"}}}});
        let k = |v: Value| coerce_arguments(&keys, &v);
        assert_eq!(
            k(json!({"press":"ctrl+s enter"}))["press"],
            json!(["ctrl+s", "enter"])
        );
        assert_eq!(k(json!({"keys":"ctrl+s"}))["keys"], json!(["ctrl", "s"]));
        assert_eq!(
            k(json!({"to":"a@x.com, b@y.com"}))["to"],
            json!(["a@x.com", "b@y.com"])
        );
        assert_eq!(
            k(json!({"milestones":"Write it, then check"}))["milestones"],
            json!(["Write it, then check"])
        );
        assert_eq!(
            k(json!({"region":"10,20,300,40"}))["region"],
            json!([10, 20, 300, 40])
        );
        assert_eq!(
            k(json!({"globs":"**/*.{rs,toml}"}))["globs"],
            json!(["**/*.{rs,toml}"])
        );
        let file = json!({"type":"object","required":["path","content"],"properties":{"path":{"type":"string"},"content":{"type":"string"},"append":{"type":"boolean"}}});
        assert_eq!(
            coerce_arguments(
                &file,
                &json!({"file_path":"C:\\a.json","content":{"a":1},"append":"no"})
            ),
            json!({"path":"C:\\a.json","content":"{\n  \"a\": 1\n}","append":false})
        );
        assert_eq!(normalize_tool_name("bash"), "run_shell");
        assert_eq!(normalize_tool_name("press_key"), "desktop");
        assert_eq!(normalize_tool_name("set_volume"), "system_volume");
        assert_eq!(normalize_tool_name("open_url"), "browser_navigate");
        // Names other agents' skills use.
        assert_eq!(normalize_tool_name("terminal"), "run_shell");
        assert_eq!(normalize_tool_name("pty"), "pty_terminal");
        assert_eq!(normalize_tool_name("web_extract"), "fetch_url");
        assert_eq!(normalize_tool_name("skill_view"), "read_skill_file");
        assert_eq!(normalize_tool_name("execute_code"), "run_python");
    }
}
