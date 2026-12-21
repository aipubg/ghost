//! Tools merged from GhostFlow (file toolset, FileMemory, python_runner,
//! deep-research reports, call_user), GhostDots (space pages) and GhostFuse
//! (goals). tools.rs calls in here for specs and dispatch.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use super::provider::ToolSpec;
use super::{docs, files, goals, RunCtx};

fn spec(name: &str, description: &str, props: Value, required: &[&str]) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: json!({ "type": "object", "properties": props, "required": required }),
    }
}

fn s(desc: &str) -> Value {
    json!({ "type": "string", "description": desc })
}

const SIDE_EFFECTS: &[&str] = &[
    "create_artifact",
    "update_artifact",
    "page_write_section",
    "page_delete_section",
    "page_reorder",
    "goal_add",
    "goal_update",
    "undo_file_change",
    "edit_lines",
    "replace_text",
    "make_folder",
    "copy_path",
    "move_path",
    "recycle_path",
    "run_python",
    "a2a_call",
    "playbook_save",
    "draft_create",
    "draft_update",
    "draft_send",
    "draft_confirm_sent",
    "fill_pdf_form",
    "skill_create",
    "skill_update",
    "skill_rollback",
    "agent_profile_set",
    "hand_to_user",
    "input_control",
];

/// Tools that change something (kept from read-only workflow roles).
pub fn is_side_effect(name: &str) -> bool {
    SIDE_EFFECTS.contains(&name)
}

pub fn specs(ctx: &RunCtx) -> Vec<ToolSpec> {
    let mut v = vec![
        spec("create_artifact", "Create an artifact: a standalone deliverable shown to the user in a side panel (web page, document, code file, SVG, diagram). Returns its id.",
            json!({ "title": s("Short title"), "kind": { "type": "string", "enum": ["html", "markdown", "code", "svg", "mermaid", "text"] },
                    "language": s("Programming language when kind is code, e.g. rust, python"), "content": s("The full content") }), &["title", "kind", "content"]),
        spec("update_artifact", "Replace an artifact's content with a new full version (the old version is kept). Pass expected_version (the version you read) so a change someone made in between is not overwritten.",
            json!({ "id": s("Artifact id"), "content": s("The full new content"), "title": s("New title (optional)"),
                    "expected_version": { "type": "integer", "description": "The version you based this edit on" } }), &["id", "content"]),
        spec("list_artifacts", "List artifacts made before (newest first) with ids, to reopen or update one.",
            json!({ "limit": { "type": "integer" } }), &[]),
        spec("search_conversations", "Search your past conversations with the user (their requests and your answers). Use it when the user refers to something discussed before.",
            json!({ "query": s("Words to look for"), "limit": { "type": "integer", "description": "Max results (default 8)" } }), &["query"]),
        spec("list_file_changes", "List recent file changes Ghost made (write_file, edit_lines, replace_text), newest first, with ids for undo_file_change.",
            json!({ "path": s("Only changes to this file (optional)"), "limit": { "type": "integer" } }), &[]),
        spec("undo_file_change", "Undo a file change Ghost made: restores the earlier version (a file Ghost created goes to the Recycle Bin). Give the change id, or a path to undo its latest change; with neither, undoes the newest change.",
            json!({ "id": { "type": "integer" }, "path": s("Absolute path of the file") }), &[]),
        spec("search_files", "Find files by `name` (words of it, *.pdf, or * for all), newest or largest first; or search for a text `pattern` inside the files of a folder (like grep; also inside PDF, Word and Excel). The text search skips node_modules, target, .git and hidden files.",
            json!({ "path": s("Absolute folder to search (by name: the user's home folder if left out)"), "name": s("Find by file name instead of by text"), "sort": { "type": "string", "enum": ["newest", "largest"], "description": "By name: which come first (default newest)" }, "pattern": s("Text or regex to look for inside files"),
                    "regex": { "type": "boolean", "description": "Treat pattern as a regex (default true)" },
                    "case_sensitive": { "type": "boolean" },
                    "globs": { "type": "array", "items": { "type": "string" }, "description": "Only files matching these, e.g. **/*.rs" },
                    "exclude_globs": { "type": "array", "items": { "type": "string" } },
                    "context": { "type": "integer", "description": "Lines of context around each match (default 2)" },
                    "max_results": { "type": "integer" } }), &[]),
        spec("read_lines", "Read numbered lines of a text file (up to 400 at a time). Use before edit_lines.",
            json!({ "path": s("Absolute path"), "start": { "type": "integer" }, "end": { "type": "integer" } }), &["path", "start"]),
        spec("index_folder", "Index a folder's text files so search_index can find passages in them later. Re-run to pick up changes.",
            json!({ "path": s("Absolute folder"), "extensions": { "type": "array", "items": { "type": "string" } } }), &["path"]),
        spec("search_index", "Search the folders indexed with index_folder; returns file:line and the matching passage.",
            json!({ "query": s("Words to look for"), "folder": s("Limit to one indexed folder") }), &["query"]),
        spec("page_list", "List the pages (documents) Ghost keeps.", json!({}), &[]),
        spec("page_read", "Read a page, or one section of it.", json!({ "name": s("Page name"), "section": s("Section title") }), &["name"]),
        spec("page_outline", "List a page's sections with word counts.", json!({ "name": s("Page name") }), &["name"]),
        spec("page_write_section", "Create a page or write one section of it (a report chapter, notes). mode=replace rewrites the section, mode=append adds to it.",
            json!({ "name": s("Page name"), "section": s("Section title"), "content": s("Markdown text"),
                    "mode": { "type": "string", "enum": ["replace", "append"] } }), &["name", "section", "content"]),
        spec("page_delete_section", "Delete one section of a page.", json!({ "name": s("Page name"), "section": s("Section title") }), &["name", "section"]),
        spec("page_reorder", "Put a page's sections in a new order.",
            json!({ "name": s("Page name"), "order": { "type": "array", "items": { "type": "string" } } }), &["name", "order"]),
        spec("goal_add", "Record a goal the user is working toward, with optional milestones.",
            json!({ "title": s("Goal"), "description": s("Details"), "milestones": { "type": "array", "items": { "type": "string" } } }), &["title"]),
        spec("goal_list", "List the user's goals and milestone progress.", json!({ "include_done": { "type": "boolean" } }), &[]),
        spec("goal_update", "Tick a milestone (1-based) and/or set a goal's status.",
            json!({ "id": s("Goal id (first 8 characters are enough)"), "milestone": { "type": "integer" },
                    "done": { "type": "boolean" }, "status": { "type": "string", "enum": ["active", "paused", "completed"] } }), &["id"]),
        spec("edit_lines", "Replace a range of lines in a text file (keeps its encoding and line endings). end = start-1 inserts before start.",
            json!({ "path": s("Absolute path"), "start": { "type": "integer" }, "end": { "type": "integer" }, "replacement": s("New text; empty deletes the lines") }), &["path", "start", "replacement"]),
        spec("replace_text", "Replace an exact snippet in a text file. It must occur exactly `count` times (default 1).",
            json!({ "path": s("Absolute path"), "find": s("Exact existing text"), "replace": s("New text"), "count": { "type": "integer" } }), &["path", "find", "replace"]),
        spec("make_folder", "Create a folder (and its parents).", json!({ "path": s("Absolute path") }), &["path"]),
        spec("copy_path", "Copy a file or folder to a new location.", json!({ "from": s("Absolute path"), "to": s("Absolute path") }), &["from", "to"]),
        spec("move_path", "Move or rename a file or folder.", json!({ "from": s("Absolute path"), "to": s("Absolute path") }), &["from", "to"]),
        spec("recycle_path", "Delete a file or folder by moving it to the Recycle Bin.", json!({ "path": s("Absolute path") }), &["path"]),
        spec("run_python", "Run a short Python script and return its output (isolated mode, temporary folder).",
            json!({ "code": s("Python source"), "timeout_secs": { "type": "integer", "description": "Default 60, max 300" } }), &["code"]),
        spec("playbook_find", "Look up the user's saved ways of doing a kind of task (steps that worked and they liked). Check before multi-step work you may have done before.",
            json!({ "query": s("What the task is about") }), &["query"]),
        spec("playbook_save", "Save how the previous task was done as a playbook, when the user asks you to remember the way you did it. Ghost reuses it for similar tasks.",
            json!({ "title": s("Short name, e.g. 'Export invoice PDF from Tally'"), "notes": s("Anything the user wants done differently next time") }), &[]),
        spec("a2a_peers", "List the outside AI agents (A2A peers) the user set up, which a2a_call can reach.", json!({}), &[]),
        spec("a2a_call", "Send a task to an outside AI agent over the A2A protocol and wait for its answer. Only peers the user configured can be called. Give task_id instead of message to check a task that was still running.",
            json!({ "peer": s("Peer name from a2a_peers"), "message": s("What to ask the agent"),
                    "task_id": s("Check an earlier task instead of sending a new message"),
                    "wait_secs": { "type": "integer", "description": "How long to wait for the answer (default 90, max 600)" } }), &["peer"]),
        spec("draft_create", "Write an email or calendar-event draft for the user to review. Returns the draft id, its version and an exact preview. Nothing is sent.",
            json!({ "kind": { "type": "string", "enum": ["email", "event"] },
                    "to": { "type": "array", "items": { "type": "string" }, "description": "Recipient (email) or invitee (event) addresses" },
                    "cc": { "type": "array", "items": { "type": "string" } },
                    "subject": s("Email subject, or the event title"), "body": s("Email text, or the event description"),
                    "start": s("Events: local start, e.g. 2026-12-03 15:00"), "end": s("Events: local end"), "location": s("Events: place or meeting link") }), &["kind"]),
        spec("draft_update", "Change a draft. Give the version you are editing; if the draft changed since, the edit is refused so nothing is overwritten. Only the fields you pass change.",
            json!({ "id": s("Draft id"), "expected_version": { "type": "integer" },
                    "to": { "type": "array", "items": { "type": "string" } }, "cc": { "type": "array", "items": { "type": "string" } },
                    "subject": s("New subject/title"), "body": s("New text"), "start": s("New start"), "end": s("New end"), "location": s("New place") }), &["id", "expected_version"]),
        spec("draft_show", "Show a draft exactly as it will be sent, with its current version.", json!({ "id": s("Draft id") }), &["id"]),
        spec("draft_confirm_sent", "Record that the user said they sent a draft that was opened in their mail or calendar app. Only on their word; it can't be changed afterwards.", json!({ "id": s("Draft id") }), &["id"]),
        spec("draft_send", "Send a draft the user has seen: give the exact version shown. The user approves that exact text first; if the draft changed it is not sent. Opens it in the user's mail or calendar app; the final click is theirs, so this does NOT mean it was sent. When they say they sent it, call draft_confirm_sent.",
            json!({ "id": s("Draft id"), "version": { "type": "integer", "description": "The version the user saw" } }), &["id", "version"]),
        spec("pdf_form_fields", "List a PDF form's fillable fields: exact names, types, current values and allowed choices. Do this before fill_pdf_form.",
            json!({ "path": s("Absolute path of the PDF") }), &["path"]),
        spec("fill_pdf_form", "Fill a PDF form's fields into a NEW file (the original is never changed), then read it back and report which fields hold which value. Field names must be exact (from pdf_form_fields). Signature fields are left to the user.",
            json!({ "path": s("Absolute path of the PDF form"),
                    "values": { "type": "object", "description": "Field name → value. Checkboxes take true/false." },
                    "output": s("Absolute path for the filled copy (default: '<name> (filled).pdf' next to it)") }), &["path", "values"]),
        spec("skill_create", "Create a new Ghost skill (writes SKILL.md with YAML frontmatter, validates it, and updates Ghost's skills list). Use after setting up or inspecting a repo that needs a custom SKILL.md.",
            json!({ "name": s("Short kebab-case skill name (e.g. 'my-repo-tool')"),
                    "description": s("1-600 chars describing when Ghost should use this skill"),
                    "instructions": s("Full actionable markdown instructions for the skill"),
                    "allowed_tools": { "type": "array", "items": { "type": "string" }, "description": "Optional list of allowed tool names" } }),
            &["name", "description", "instructions"]),
        spec("skill_history", "Show a user skill's saved versions (who changed it, when, why).", json!({ "name": s("Skill name"), "version": { "type": "integer", "description": "Also show this version's text" } }), &["name"]),
        spec("skill_update", "Improve a user skill's instructions. The current text is kept as a version, so it can be rolled back. Use only for a change the user asked for or that was verified to work better.",
            json!({ "name": s("Skill name"), "instructions": s("The full new instructions (markdown)"), "description": s("New 'use when…' line (optional)"), "reason": s("Why it changed") }), &["name", "instructions", "reason"]),
        spec("skill_rollback", "Bring back an earlier version of a user skill (saved as a new version; nothing is lost).",
            json!({ "name": s("Skill name"), "version": { "type": "integer" } }), &["name", "version"]),
        spec("agent_profiles", "List helper-agent profiles: which tools each may use and whether its writes are confined to its own workspace.", json!({}), &[]),
        spec("agent_profile_set", "Set a helper agent's profile when the user asks to limit it: allowed/denied tools (exact names or prefix*), and confine_writes to keep its file writes inside its own workspace (plus write_roots).",
            json!({ "agent_id": s("Helper agent id"), "tools_allow": { "type": "array", "items": { "type": "string" } },
                    "tools_deny": { "type": "array", "items": { "type": "string" } }, "confine_writes": { "type": "boolean" },
                    "write_roots": { "type": "array", "items": { "type": "string" }, "description": "Extra folders it may write in" },
                    "notes": s("What this agent is for") }), &["agent_id"]),
        spec("hand_to_user", "Hand the mouse and keyboard to the user for something only they should do (sign in, solve a CAPTCHA, pick a personal option) and wait until they hand back; returns the screen as it is then.",
            json!({ "reason": s("What the user needs to do, in one sentence") }), &["reason"]),
        spec("input_control", "Who has the mouse and keyboard. While Ghost acts, the user's own input is held back by itself (Esc twice gives them control). \
             hold: ask the user not to touch for a while because the work must not be disturbed (a long form, a drag across apps, an install dialog); they are told why; use it only when it matters, and release when done. \
             release: end a hold. give_to_user: the user asks for control (\"ruko\", \"mujhe control do\", \"main karta hoon\"); returns at once. \
             take_back: the user says Ghost may go on (\"ab tum karo\", \"continue\"). status: what holds now.",
            json!({ "action": { "type": "string", "enum": ["hold", "release", "give_to_user", "take_back", "status"] },
                    "seconds": { "type": "integer", "description": "hold: how long, at most 120" },
                    "reason": s("hold / give_to_user: why, in one short sentence in the user's language") }), &["action"]),
    ];
    // A queued task may ask too: it is paused and continues once the user answers.
    if !ctx.background || super::questions::current_task().is_some() {
        v.push(spec(
            "ask_user",
            if ctx.background {
                "Ask the user a question this task can't continue without. The task pauses (even across a restart) and continues once they answer. Use only when guessing would be wrong."
            } else {
                "Ask the user a question that needs a free-text answer (when no list of options fits)."
            },
            json!({ "question": s("The question") }),
            &["question"],
        ));
    }
    v
}

fn arg<'a>(input: &'a Value, key: &str) -> Result<&'a str> {
    input[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("`{key}` is required"))
}

fn strings(input: &Value, key: &str) -> Vec<String> {
    input[key]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// What an edit did, and whether the file is still well formed after it.
async fn with_form(path: &std::path::Path, done: String) -> String {
    let wrong = match files::read_text(path) {
        Ok((text, _)) => files::form_error(path, &text).await,
        Err(_) => None,
    };
    match wrong {
        Some(w) => format!("{done}\nPROBLEM: {w}. Fix it now."),
        None => done,
    }
}

/// Ok(None) when the tool isn't one of these.
pub async fn dispatch(ctx: &RunCtx, name: &str, input: &Value) -> Result<Option<String>> {
    let db = &ctx.shared.db;
    let dir = &ctx.shared.dir;
    Ok(Some(match name {
        "search_files" => {
            let text = input["pattern"].as_str().unwrap_or("").trim();
            if let Some(name) = input["name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .map(str::to_owned)
            {
                if text.is_empty() {
                    let root = input["path"]
                        .as_str()
                        .filter(|p| !p.trim().is_empty())
                        .map(files::absolute)
                        .transpose()?;
                    let most = input["max_results"].as_u64().unwrap_or(40).clamp(1, 200) as usize;
                    let largest = input["sort"] == "largest";
                    return Ok(Some(
                        tokio::task::spawn_blocking(move || {
                            files::find_names(root.as_deref(), &name, most, largest)
                        })
                        .await??,
                    ));
                }
            }
            let root = files::absolute(arg(input, "path")?)?;
            let o = files::SearchOptions {
                pattern: arg(input, "pattern")?.to_owned(),
                regex: input["regex"].as_bool().unwrap_or(true),
                case_sensitive: input["case_sensitive"].as_bool().unwrap_or(false),
                include: strings(input, "globs")
                    .into_iter()
                    .chain(
                        input["name"]
                            .as_str()
                            .filter(|n| n.contains('*'))
                            .map(str::to_owned),
                    )
                    .collect(),
                exclude: strings(input, "exclude_globs"),
                max_results: input["max_results"].as_u64().unwrap_or(200).clamp(1, 1000) as usize,
                context: input["context"].as_u64().unwrap_or(2).min(10) as usize,
                include_hidden: false,
            };
            tokio::task::spawn_blocking(move || files::search(&root, &o)).await??
        }
        "read_lines" => {
            let p = files::absolute(arg(input, "path")?)?;
            let out = files::read_lines(
                &p,
                input["start"].as_u64().unwrap_or(1) as usize,
                input["end"].as_u64().map(|e| e as usize),
            )?;
            let _ = super::coordination::FILE_VERSIONS
                .observe_read(&p, &super::orchestration_tools::active_owner_id());
            out
        }
        "index_folder" => {
            let folder = files::absolute(arg(input, "path")?)?;
            let exts = strings(input, "extensions");
            let shared = ctx.shared.clone();
            ctx.sink.line(&format!("▸ Indexing {}", folder.display()));
            tokio::task::spawn_blocking(move || files::index_folder(&shared.db, &folder, &exts))
                .await??
        }
        "search_index" => files::search_index(db, arg(input, "query")?, input["folder"].as_str())?,
        "page_list" => {
            let pages = docs::list(dir)?;
            if pages.is_empty() {
                "No pages yet.".into()
            } else {
                pages
                    .iter()
                    .map(|(n, s, b)| format!("{n} ({s} sections, {b} bytes)"))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "page_read" => docs::read(dir, arg(input, "name")?, input["section"].as_str())?,
        "page_outline" => docs::outline(dir, arg(input, "name")?)?,
        "page_write_section" => docs::write_section(
            dir,
            arg(input, "name")?,
            arg(input, "section")?,
            input["content"].as_str().unwrap_or(""),
            input["mode"].as_str().unwrap_or("replace"),
        )?,
        "page_delete_section" => {
            docs::delete_section(dir, arg(input, "name")?, arg(input, "section")?)?
        }
        "page_reorder" => docs::reorder(dir, arg(input, "name")?, &strings(input, "order"))?,
        "goal_add" => goals::render(&goals::add(
            db,
            arg(input, "title")?,
            input["description"].as_str().unwrap_or(""),
            &strings(input, "milestones"),
        )?),
        "goal_list" => {
            let list = goals::list(db, input["include_done"].as_bool().unwrap_or(false))?;
            if list.is_empty() {
                "No goals recorded.".into()
            } else {
                list.iter()
                    .map(goals::render)
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "goal_update" => goals::render(&goals::update(
            db,
            arg(input, "id")?,
            input["milestone"].as_u64().map(|m| m as usize),
            input["done"].as_bool().unwrap_or(true),
            input["status"].as_str(),
        )?),
        "edit_lines" => {
            let p = files::absolute(arg(input, "path")?)?;
            let owner = super::orchestration_tools::active_owner_id();
            super::coordination::FILE_VERSIONS.prepare_write(
                &p,
                &owner,
                input["expected_version"].as_u64(),
                input["expected_sha256"].as_str(),
            )?;
            super::personal::checkpoint(dir, &p, "edit_lines");
            let start = input["start"].as_u64().context("`start` is required")? as usize;
            let res = files::edit_lines(
                &p,
                start,
                input["end"].as_u64().map(|e| e as usize),
                input["replacement"].as_str().unwrap_or(""),
            )?;
            if let Ok(bytes) = std::fs::read(&p) {
                super::coordination::FILE_VERSIONS.commit_write(&p, &owner, &bytes);
            }
            files::refresh_index(db, &p);
            with_form(&p, res).await
        }
        "replace_text" => {
            let p = files::absolute(arg(input, "path")?)?;
            let owner = super::orchestration_tools::active_owner_id();
            super::coordination::FILE_VERSIONS.prepare_write(
                &p,
                &owner,
                input["expected_version"].as_u64(),
                input["expected_sha256"].as_str(),
            )?;
            super::personal::checkpoint(dir, &p, "replace_text");
            let res = files::replace_text(
                &p,
                input["find"].as_str().unwrap_or(""),
                input["replace"].as_str().unwrap_or(""),
                input["count"].as_u64().unwrap_or(1) as usize,
            )?;
            if let Ok(bytes) = std::fs::read(&p) {
                super::coordination::FILE_VERSIONS.commit_write(&p, &owner, &bytes);
            }
            files::refresh_index(db, &p);
            with_form(&p, res).await
        }
        "create_artifact" => {
            let a = super::studio::create(
                dir,
                arg(input, "title")?,
                arg(input, "kind")?,
                input["language"].as_str().unwrap_or(""),
                input["content"].as_str().unwrap_or(""),
            )?;
            ctx.sink.artifact(&serde_json::json!(a));
            format!(
                "Created artifact {} “{}” (version 1); the user can see it now.",
                a.id, a.title
            )
        }
        "update_artifact" => {
            let a = super::studio::update_checked(
                dir,
                arg(input, "id")?,
                input["content"].as_str().unwrap_or(""),
                input["title"].as_str(),
                input["expected_version"].as_u64().map(|v| v as u32),
            )?;
            ctx.sink.artifact(&serde_json::json!(a));
            format!(
                "Updated artifact {} “{}” to version {}.",
                a.id, a.title, a.version
            )
        }
        "list_artifacts" => {
            let all = super::studio::list(dir);
            if all.is_empty() {
                "No artifacts yet.".into()
            } else {
                all.iter()
                    .take(input["limit"].as_u64().unwrap_or(20).min(100) as usize)
                    .map(|a| {
                        format!(
                            "{} · {} · {}{} · v{}",
                            a.id,
                            a.title,
                            a.kind,
                            if a.language.is_empty() {
                                String::new()
                            } else {
                                format!("/{}", a.language)
                            },
                            a.version
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "search_conversations" => super::personal::search_conversations(
            db,
            arg(input, "query")?,
            input["limit"].as_u64().unwrap_or(8) as usize,
        )?,
        "list_file_changes" => super::personal::changes_text(
            dir,
            input["path"].as_str(),
            input["limit"].as_u64().unwrap_or(20).min(100) as usize,
        ),
        "undo_file_change" => {
            let done = super::personal::undo(dir, input["id"].as_u64(), input["path"].as_str())?;
            if let Some(p) = input["path"].as_str() {
                files::refresh_index(db, std::path::Path::new(p));
            }
            done
        }
        "make_folder" => files::make_folder(&files::absolute(arg(input, "path")?)?)?,
        "copy_path" => files::copy_path(
            &files::absolute(arg(input, "from")?)?,
            &files::absolute(arg(input, "to")?)?,
        )?,
        "move_path" => {
            let (from, to) = (
                files::absolute(arg(input, "from")?)?,
                files::absolute(arg(input, "to")?)?,
            );
            let done = files::move_path(&from, &to)?;
            files::refresh_index(db, &from);
            done
        }
        "recycle_path" => {
            let p = files::absolute(arg(input, "path")?)?;
            let gone = p.clone();
            let done = tokio::task::spawn_blocking(move || files::recycle(&p)).await??;
            files::refresh_index(db, &gone);
            done
        }
        "run_python" => {
            files::run_python(
                arg(input, "code")?,
                input["timeout_secs"].as_u64().unwrap_or(60).clamp(1, 300),
            )
            .await?
        }
        "playbook_find" => super::playbooks::find_text(db, arg(input, "query")?)?,
        "playbook_save" => {
            if ctx.background {
                bail!("playbooks are saved from the user's own conversations, not background runs");
            }
            let p = super::playbooks::save_last(
                db,
                input["title"].as_str(),
                input["notes"].as_str().unwrap_or(""),
            )?;
            format!(
                "Saved playbook \"{}\" with {} steps. Similar tasks will follow it.",
                p.title,
                p.steps.len()
            )
        }
        "a2a_peers" => super::a2a::peers_text(dir),
        "a2a_call" => {
            let hops = super::inbound::parse_marker(&ctx.request).map_or(0, |m| m.hops);
            let peer = arg(input, "peer")?;
            match input["task_id"].as_str().filter(|t| !t.trim().is_empty()) {
                Some(task_id) => super::a2a::check_task(dir, peer, task_id, hops).await?,
                None => {
                    let wait = input["wait_secs"].as_u64().unwrap_or(90);
                    ctx.sink.line(&format!("▸ Asking agent {peer}"));
                    super::a2a::call_peer(dir, peer, arg(input, "message")?, hops, wait).await?
                }
            }
        }
        "ask_user" => {
            if ctx.background && super::questions::current_task().is_none() {
                bail!("can't ask the user during a background task");
            }
            format!(
                "The user answered: {}",
                super::ask_user(ctx, arg(input, "question")?).await?
            )
        }
        "draft_create" => {
            let d = super::drafts::create(db, arg(input, "kind")?, input)?;
            format!("{}\nShow this to the user; send it with draft_send id={} version={} once they are happy.", super::drafts::preview_text(&d), d.id, d.version)
        }
        "draft_update" => {
            let expected = input["expected_version"]
                .as_i64()
                .context("`expected_version` is required")?;
            let d = super::drafts::update(db, arg(input, "id")?, expected, input)?;
            super::drafts::preview_text(&d)
        }
        "draft_show" => {
            let d = super::drafts::get(db, arg(input, "id")?)?;
            let mut s = super::drafts::preview_text(&d);
            if d.status == "sent" {
                s.push_str(&format!(
                    "\n(Sent — version {}.)",
                    d.sent_version.unwrap_or(d.version)
                ));
            } else if d.status == "opened" {
                s.push_str(&format!(
                    "\n(Opened in the mail or calendar app — version {}. Not confirmed as sent.)",
                    d.sent_version.unwrap_or(d.version)
                ));
            }
            s
        }
        "draft_confirm_sent" => {
            let d = super::drafts::confirm_sent(db, arg(input, "id")?)?;
            format!(
                "Recorded as sent: draft {} (version {}).",
                d.id,
                d.sent_version.unwrap_or(d.version)
            )
        }
        "draft_send" => {
            let id = arg(input, "id")?;
            let version = input["version"]
                .as_i64()
                .context("`version` is the version the user saw")?;
            let d = super::drafts::ready_to_send(db, id, version)?;
            if ctx.background {
                ctx.sink.notify(
                    "A draft is waiting for you",
                    &format!(
                        "{} — open Ghost to check and send it.",
                        super::text::preview(&d.fields.subject, 80)
                    ),
                );
                bail!("sending needs the user's OK in a conversation; draft {id} (version {version}) is saved for them");
            }
            let hash = super::drafts::content_hash(&d);
            let approved = super::actions::approve_exact(
                ctx,
                "draft_send",
                &json!({ "draft": d.id, "version": d.version, "content": hash }),
                &format!(
                    "{}Open this {} to send it?\n\n{}",
                    if d.status == "opened" {
                        "It was opened before. If you already sent it, choose no and say so.\n"
                    } else {
                        ""
                    },
                    if d.kind == "event" {
                        "invitation"
                    } else {
                        "email"
                    },
                    super::drafts::preview_text(&d)
                ),
                "",
            )
            .await?;
            if !approved {
                return Ok(Some(
                    "Not sent: the user did not approve it. The draft is kept.".into(),
                ));
            }
            // It may have changed while the user was reading: send only what they approved.
            let now = super::drafts::ready_to_send(db, id, version)?;
            if super::drafts::content_hash(&now) != hash {
                bail!("not sent: the draft changed while waiting for approval");
            }
            let how = if now.kind == "event" {
                super::drafts::open_event(dir, &now).await?
            } else {
                super::drafts::open_email(&now).await?
            };
            super::drafts::mark_opened(db, &now)?;
            format!("{how} (Draft {id} version {version} is open there. It is not known to be sent until the user says so; then call draft_confirm_sent.)")
        }
        "pdf_form_fields" => super::pdfform::fields(arg(input, "path")?).await?,
        "fill_pdf_form" => {
            super::pdfform::fill(
                arg(input, "path")?,
                &input["values"],
                input["output"].as_str(),
            )
            .await?
        }
        "skill_create" => {
            let root = super::skills::writable_skills_dir(dir);
            let allowed = strings(input, "allowed_tools");
            let file = super::skills::create(
                &root,
                arg(input, "name")?,
                arg(input, "description")?,
                arg(input, "instructions")?,
                &allowed,
            )?;
            ctx.shared.invalidate_skills_cache();
            ctx.sink.skills_updated();
            format!("Created & verified skill at {}. Ghost's skills list is updated and ready to activate.", file.display())
        }
        "skill_history" => {
            let roots = super::skills::user_skill_roots(dir);
            let (_, skill_dir) =
                super::skillver::user_skill_dir_in_roots(&roots, arg(input, "name")?)?;
            let log = super::skillver::history(&skill_dir);
            let mut s = if log.is_empty() {
                "No earlier versions yet (it has not been changed since versioning began).\n"
                    .to_owned()
            } else {
                log.iter()
                    .map(|v| {
                        format!(
                            "v{} · {} · {}{}\n",
                            v.version,
                            super::text::preview(&v.source, 60),
                            chrono::DateTime::from_timestamp_millis(v.ts)
                                .map(|d| d
                                    .with_timezone(&chrono::Local)
                                    .format("%d %b %Y %H:%M")
                                    .to_string())
                                .unwrap_or_default(),
                            if v.reason.is_empty() {
                                String::new()
                            } else {
                                format!(" · {}", v.reason)
                            }
                        )
                    })
                    .collect()
            };
            if let Some(v) = input["version"].as_u64() {
                s.push_str(&format!(
                    "\n--- v{v} ---\n{}",
                    super::skillver::read_version(&skill_dir, v as u32)?
                ));
            }
            s
        }
        "skill_update" => {
            let roots = super::skills::user_skill_roots(dir);
            let v = super::skillver::update_in_roots(
                &roots,
                arg(input, "name")?,
                arg(input, "instructions")?,
                input["description"].as_str(),
                if ctx.background {
                    "agent (background)"
                } else {
                    "agent"
                },
                input["reason"].as_str().unwrap_or(""),
            )?;
            ctx.shared.invalidate_skills_cache();
            ctx.sink.skills_updated();
            format!(
                "Saved as version {v}. The previous version can be restored with skill_rollback."
            )
        }
        "skill_rollback" => {
            let roots = super::skills::user_skill_roots(dir);
            let (_, skill_dir) =
                super::skillver::user_skill_dir_in_roots(&roots, arg(input, "name")?)?;
            let to = input["version"].as_u64().context("`version` is required")? as u32;
            let v = super::skillver::rollback(&skill_dir, to)?;
            ctx.shared.invalidate_skills_cache();
            ctx.sink.skills_updated();
            format!("Restored version {to}; it is now version {v}.")
        }
        "agent_profiles" => {
            let list = super::profiles::list(dir);
            if list.is_empty() {
                "No helper-agent profiles; helpers can use any tool. Each still has its own workspace folder.".into()
            } else {
                list.iter()
                    .map(|(id, p)| {
                        format!(
                            "{id}: allow [{}] deny [{}]{}{}\n",
                            p.tools_allow.join(", "),
                            p.tools_deny.join(", "),
                            if p.confine_writes {
                                " · writes only in its workspace"
                            } else {
                                ""
                            },
                            if p.notes.is_empty() {
                                String::new()
                            } else {
                                format!(" · {}", p.notes)
                            }
                        )
                    })
                    .collect()
            }
        }
        "agent_profile_set" => {
            if ctx.background {
                bail!("agent profiles are set from the user's own conversation");
            }
            let id = super::memory::normalize_agent_id(arg(input, "agent_id")?);
            let strings = |k: &str| -> Vec<String> {
                input[k]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str())
                    .map(|x| x.trim().to_owned())
                    .filter(|x| !x.is_empty())
                    .collect()
            };
            let mut p = super::profiles::load(dir, &id).unwrap_or_default();
            if !input["tools_allow"].is_null() {
                p.tools_allow = strings("tools_allow");
            }
            if !input["tools_deny"].is_null() {
                p.tools_deny = strings("tools_deny");
            }
            if !input["write_roots"].is_null() {
                p.write_roots = strings("write_roots");
            }
            if let Some(b) = input["confine_writes"].as_bool() {
                p.confine_writes = b;
            }
            if let Some(n) = input["notes"].as_str() {
                p.notes = n.trim().to_owned();
            }
            let file = super::profiles::save(dir, &id, &p)?;
            format!(
                "Saved {id}'s profile ({}). Its workspace: {}",
                file.display(),
                super::profiles::workspace(dir, &id).display()
            )
        }
        _ => return Ok(None),
    }))
}
