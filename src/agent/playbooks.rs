//! Playbooks: ways of working the user liked, kept so the next similar task is
//! done the same way, faster.
//!
//! A playbook is saved when the user says a run went well ("perfect", "badiya",
//! "kaam ho gaya"), presses "Save this way" in the app, or asks Ghost to remember
//! how it did something. Similar requests get the best playbook in their context
//! and its tools switched on from the start, so there's no rediscovery. Later
//! praise or complaints move its score. Work style rules (when to hand work to the
//! background or to helper agents) live next to it in work_style.json.

use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::db::Db;
use super::memory::query_terms;
use super::patterns::Step;
use super::text::{preview, unix_ms};

const MAX_PLAYBOOKS: i64 = 300;
/// Term overlap needed before a playbook is offered for a request.
const MATCH: f64 = 0.3;

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS playbooks (
                id TEXT PRIMARY KEY,
                ts INTEGER NOT NULL,
                updated INTEGER NOT NULL,
                title TEXT NOT NULL,
                request TEXT NOT NULL,
                terms TEXT NOT NULL,
                steps TEXT NOT NULL,
                tools TEXT NOT NULL,
                notes TEXT NOT NULL DEFAULT '',
                wins INTEGER NOT NULL DEFAULT 1,
                losses INTEGER NOT NULL DEFAULT 0,
                uses INTEGER NOT NULL DEFAULT 0,
                last_used INTEGER NOT NULL DEFAULT 0,
                pinned INTEGER NOT NULL DEFAULT 0,
                enabled INTEGER NOT NULL DEFAULT 1
            );",
        )?;
        Ok(())
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Playbook {
    pub id: String,
    pub ts: i64,
    pub updated: i64,
    pub title: String,
    pub request: String,
    pub steps: Vec<String>,
    pub tools: Vec<String>,
    pub notes: String,
    pub wins: i64,
    pub losses: i64,
    pub uses: i64,
    pub last_used: i64,
    pub pinned: bool,
    pub enabled: bool,
}

impl Playbook {
    pub fn confidence(&self) -> f64 {
        (self.wins as f64 + 1.0) / ((self.wins + self.losses) as f64 + 2.0)
    }
}

fn terms_of(text: &str) -> HashSet<String> {
    query_terms(text).into_iter().collect()
}

fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    a.intersection(b).count() as f64 / a.union(b).count() as f64
}

const COLS: &str = "id, ts, updated, title, request, steps, tools, notes, wins, losses, uses, last_used, pinned, enabled, terms";

fn row(r: &rusqlite::Row) -> rusqlite::Result<(Playbook, String)> {
    let steps: String = r.get(5)?;
    let tools: String = r.get(6)?;
    Ok((
        Playbook {
            id: r.get(0)?,
            ts: r.get(1)?,
            updated: r.get(2)?,
            title: r.get(3)?,
            request: r.get(4)?,
            steps: serde_json::from_str(&steps).unwrap_or_default(),
            tools: serde_json::from_str(&tools).unwrap_or_default(),
            notes: r.get(7)?,
            wins: r.get(8)?,
            losses: r.get(9)?,
            uses: r.get(10)?,
            last_used: r.get(11)?,
            pinned: r.get(12)?,
            enabled: r.get(13)?,
        },
        r.get(14)?,
    ))
}

pub fn list(db: &Db) -> Result<Vec<Playbook>> {
    db.with(|c| {
        let mut st = c.prepare(&format!(
            "SELECT {COLS} FROM playbooks ORDER BY pinned DESC, updated DESC LIMIT 300"
        ))?;
        let rows = st.query_map([], row)?;
        Ok(rows.filter_map(|r| r.ok()).map(|(p, _)| p).collect())
    })
}

/// Turn a tool trail into readable, de-duplicated steps (screenshots folded in).
pub fn steps_from_trail(trail: &[Step]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut last_tool = String::new();
    for s in trail.iter().filter(|s| s.ok) {
        // Looking is not a step of the way: reading a window or a screenshot is folded in.
        let look = s.tool == "desktop"
            && (s.hint.starts_with("read")
                || s.hint.starts_with("find")
                || s.hint.starts_with("windows"));
        if look || s.tool == "search_tools" || s.tool == "screen_capture" || s.tool == "see_screen"
        {
            continue;
        }
        let line = if s.hint.trim().is_empty() {
            s.tool.clone()
        } else {
            format!("{}: {}", s.tool, s.hint.trim())
        };
        if s.tool == last_tool && out.last().is_some_and(|l| *l == line) {
            continue;
        }
        last_tool = s.tool.clone();
        out.push(line);
        if out.len() >= 14 {
            break;
        }
    }
    out
}

fn tools_from_trail(trail: &[Step]) -> Vec<String> {
    let mut seen = Vec::new();
    for s in trail.iter().filter(|s| s.ok && s.tool != "search_tools") {
        if !seen.contains(&s.tool) {
            seen.push(s.tool.clone());
        }
    }
    seen.truncate(12);
    seen
}

/// Save (or strengthen) a playbook for `request` done with `trail`.
pub fn save(
    db: &Db,
    request: &str,
    trail: &[Step],
    title: Option<&str>,
    notes: &str,
) -> Result<Playbook> {
    let request = super::shield::redact(request.trim());
    let steps = steps_from_trail(trail);
    if steps.is_empty() {
        bail!("that run had no successful steps to keep");
    }
    let tools = tools_from_trail(trail);
    let terms = terms_of(&request);
    if terms.is_empty() {
        bail!("the request is too short to recognise next time");
    }
    let now = unix_ms();
    // Same kind of task with the same steps: count it as another win instead of a copy.
    let existing = list(db)?
        .into_iter()
        .find(|p| p.steps == steps && jaccard(&terms, &terms_of(&p.request)) >= MATCH);
    if let Some(p) = existing {
        db.with(|c| {
            c.execute(
                "UPDATE playbooks SET wins = wins + 1, updated = ?2 WHERE id = ?1",
                params![p.id, now],
            )?;
            Ok(())
        })?;
        return get(db, &p.id)?.context("playbook vanished");
    }
    let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
    let title = title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| preview(t, 80))
        .unwrap_or_else(|| preview(&request, 80));
    let mut sorted: Vec<&String> = terms.iter().collect();
    sorted.sort();
    let terms_s = sorted
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    db.with(|c| {
        c.execute(
            "INSERT INTO playbooks (id, ts, updated, title, request, terms, steps, tools, notes) \
             VALUES (?1, ?2, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                now,
                title,
                preview(&request, 400),
                terms_s,
                serde_json::to_string(&steps)?,
                serde_json::to_string(&tools)?,
                preview(notes, 1000)
            ],
        )?;
        c.execute(
            "DELETE FROM playbooks WHERE pinned = 0 AND id IN (SELECT id FROM playbooks WHERE pinned = 0 \
             ORDER BY (wins + 1.0) / (wins + losses + 2.0), updated LIMIT MAX(0, (SELECT COUNT(*) FROM playbooks) - ?1))",
            [MAX_PLAYBOOKS],
        )?;
        Ok(())
    })?;
    get(db, &id)?.context("playbook was not saved")
}

pub fn get(db: &Db, id: &str) -> Result<Option<Playbook>> {
    db.with(|c| {
        Ok(c.query_row(
            &format!("SELECT {COLS} FROM playbooks WHERE id = ?1"),
            [id],
            row,
        )
        .optional()?
        .map(|(p, _)| p))
    })
}

/// The latest run the user reacted to (or just finished), as (request, trail).
fn latest_run(db: &Db, max_age_ms: i64) -> Result<Option<(String, Vec<Step>)>> {
    let since = unix_ms() - max_age_ms;
    db.with(|c| {
        Ok(c.query_row(
            "SELECT request, trail FROM learning_observations WHERE ts >= ?1 ORDER BY ts DESC, rowid DESC LIMIT 1",
            [since],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
        .map(|(req, t)| (req, serde_json::from_str(&t).unwrap_or_default())))
    })
}

fn run_by_id(db: &Db, id: &str) -> Result<Option<(String, Vec<Step>)>> {
    db.with(|c| {
        Ok(c.query_row(
            "SELECT request, trail FROM learning_observations WHERE id = ?1",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
        .map(|(req, t)| (req, serde_json::from_str(&t).unwrap_or_default())))
    })
}

/// "Save this way": keep the run behind the last answer as a playbook.
pub fn save_last(db: &Db, title: Option<&str>, notes: &str) -> Result<Playbook> {
    const AGE: i64 = 6 * 60 * 60 * 1000;
    let answered =
        super::patterns::last_replied_run(db, AGE).and_then(|id| run_by_id(db, &id).ok().flatten());
    let (request, trail) = match answered {
        Some(run) => Some(run),
        None => latest_run(db, AGE)?,
    }
    .context("no recent task with steps to save; do the task first")?;
    save(db, &request, &trail, title, notes)
}

/// User praise or a complaint about run `id`: learn a playbook or lower it.
pub fn on_feedback(db: &Db, id: &str, positive: bool) {
    let Ok(Some((request, trail))) = run_by_id(db, id) else {
        return;
    };
    if positive {
        if trail.iter().filter(|s| s.ok).count() >= 2 {
            if let Err(e) = save(db, &request, &trail, None, "") {
                tracing::debug!("playbook not saved: {e:#}");
            }
        }
        return;
    }
    let terms = terms_of(&request);
    if let Ok(all) = list(db) {
        if let Some(p) = all
            .iter()
            .filter(|p| p.enabled && p.last_used > unix_ms() - 20 * 60 * 1000)
            .max_by(|a, b| {
                jaccard(&terms, &terms_of(&a.request))
                    .total_cmp(&jaccard(&terms, &terms_of(&b.request)))
            })
        {
            let _ = db.with(|c| {
                c.execute(
                    "UPDATE playbooks SET losses = losses + 1 WHERE id = ?1",
                    [&p.id],
                )?;
                Ok(())
            });
        }
    }
}

/// Best enabled playbooks for a request, strongest first.
pub fn find(db: &Db, request: &str, limit: usize) -> Result<Vec<(Playbook, f64)>> {
    let terms = terms_of(request);
    if terms.is_empty() {
        return Ok(vec![]);
    }
    let rows: Vec<(Playbook, String)> = db.with(|c| {
        let mut st = c.prepare(&format!("SELECT {COLS} FROM playbooks WHERE enabled = 1"))?;
        let rows = st.query_map([], row)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })?;
    let mut hits: Vec<(Playbook, f64)> = rows
        .into_iter()
        .filter_map(|(p, t)| {
            let j = jaccard(&terms, &t.split(' ').map(str::to_owned).collect());
            let boost = if p.pinned { 1.15 } else { 1.0 };
            (j >= MATCH && p.confidence() >= 0.4).then(|| {
                let score = j * p.confidence() * boost;
                (p, score)
            })
        })
        .collect();
    hits.sort_by(|a, b| b.1.total_cmp(&a.1));
    hits.truncate(limit);
    Ok(hits)
}

fn render(p: &Playbook) -> String {
    let mut s = format!(
        "\"{}\" (worked {} of {} times)\n",
        p.title,
        p.wins,
        p.wins + p.losses
    );
    for (i, step) in p.steps.iter().enumerate() {
        s.push_str(&format!("  {}. {step}\n", i + 1));
    }
    if !p.notes.trim().is_empty() {
        s.push_str(&format!("  Note from the user: {}\n", p.notes.trim()));
    }
    s
}

/// Context for a request: the saved way to do it, if there is one. Marks it used.
pub fn context_block(db: &Db, request: &str) -> String {
    let Ok(hits) = find(db, request, 1) else {
        return String::new();
    };
    let Some((p, _)) = hits.into_iter().next() else {
        return String::new();
    };
    let _ = db.with(|c| {
        c.execute(
            "UPDATE playbooks SET uses = uses + 1, last_used = ?2 WHERE id = ?1",
            params![p.id, unix_ms()],
        )?;
        Ok(())
    });
    format!(
        "## The user's saved way for this kind of task\nFollow these steps unless the screen or situation is different; then adapt and say what changed.\n{}\n",
        render(&p)
    )
}

/// Tools of the best matching playbook, to switch on before the first model call.
pub fn tools_for(db: &Db, request: &str) -> Vec<String> {
    find(db, request, 1)
        .ok()
        .and_then(|h| h.into_iter().next())
        .map(|(p, _)| p.tools)
        .unwrap_or_default()
}

/// Text for the `playbook_find` tool.
pub fn find_text(db: &Db, query: &str) -> Result<String> {
    let hits = find(db, query, 3)?;
    if hits.is_empty() {
        return Ok("No saved playbook matches. Work it out, and if the user likes the result it will be saved.".into());
    }
    Ok(hits
        .iter()
        .map(|(p, _)| render(p))
        .collect::<Vec<_>>()
        .join("\n"))
}

#[derive(Debug, Default, Deserialize)]
pub struct Edit {
    pub title: Option<String>,
    pub steps: Option<Vec<String>>,
    pub notes: Option<String>,
    pub pinned: Option<bool>,
    pub enabled: Option<bool>,
}

pub fn update(db: &Db, id: &str, e: Edit) -> Result<Playbook> {
    let mut p = get(db, id)?.context("no such playbook")?;
    if let Some(t) = e.title.filter(|t| !t.trim().is_empty()) {
        p.title = preview(t.trim(), 80);
    }
    if let Some(s) = e.steps {
        let s: Vec<String> = s
            .into_iter()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .take(20)
            .collect();
        if s.is_empty() {
            bail!("a playbook needs at least one step");
        }
        p.steps = s;
    }
    if let Some(n) = e.notes {
        p.notes = preview(n.trim(), 1000);
    }
    if let Some(v) = e.pinned {
        p.pinned = v;
    }
    if let Some(v) = e.enabled {
        p.enabled = v;
    }
    db.with(|c| {
        c.execute(
            "UPDATE playbooks SET title = ?2, steps = ?3, notes = ?4, pinned = ?5, enabled = ?6, updated = ?7 WHERE id = ?1",
            params![p.id, p.title, serde_json::to_string(&p.steps)?, p.notes, p.pinned, p.enabled, unix_ms()],
        )?;
        Ok(())
    })?;
    get(db, id)?.context("playbook vanished")
}

pub fn delete(db: &Db, id: &str) -> Result<bool> {
    db.with(|c| Ok(c.execute("DELETE FROM playbooks WHERE id = ?1", [id])? > 0))
}

// ── Work style: when to delegate ─────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkStyle {
    /// Hand a task to the background (with a notification) when it needs about this many steps or more.
    pub background_after_steps: u32,
    /// Split independent research or checks across helper agents.
    pub use_helpers: bool,
    /// Most helper agents at once.
    pub max_helpers: u32,
    /// No longer used: Ghost works with online models. Kept so older work_style.json files load.
    pub private_local: bool,
    /// Tell the user when a background task finishes.
    pub notify_when_done: bool,
    /// Extra rules in the user's words.
    pub rules: String,
}

impl Default for WorkStyle {
    fn default() -> Self {
        Self {
            background_after_steps: 15,
            use_helpers: true,
            max_helpers: 4,
            private_local: false,
            notify_when_done: true,
            rules: String::new(),
        }
    }
}

fn style_path(dir: &Path) -> PathBuf {
    dir.join("work_style.json")
}

impl WorkStyle {
    pub fn load(dir: &Path) -> WorkStyle {
        std::fs::read_to_string(style_path(dir))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        if self.rules.chars().count() > 2000 {
            bail!("keep the rules under 2000 characters");
        }
        std::fs::create_dir_all(dir)?;
        let tmp = style_path(dir).with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, style_path(dir))?;
        Ok(())
    }

    pub fn context_block(&self) -> String {
        let mut s = String::from("## How the user wants work split up\n");
        if self.background_after_steps > 0 {
            s.push_str(&format!(
                "- If a task will clearly take about {} or more steps, or minutes of waiting, start it as a background task (schedule_task or autopilot_start), tell the user in one line, and keep the chat free.\n",
                self.background_after_steps
            ));
        }
        if self.use_helpers {
            s.push_str(&format!(
                "- Give independent parts (separate research questions, checks, files) to helper agents with spawn_agents, at most {} at once; do quick or tightly connected work yourself.\n",
                self.max_helpers.clamp(1, 10)
            ));
        } else {
            s.push_str("- Do the work yourself; don't start helper agents.\n");
        }
        if self.notify_when_done {
            s.push_str("- When background work finishes, the user gets a notification; summarise the result there.\n");
        }
        if !self.rules.trim().is_empty() {
            s.push_str(&format!("- The user's own rules: {}\n", self.rules.trim()));
        }
        s
    }
}

/// Everything the Memory page shows about playbooks and work style.
pub fn status_json(db: &Db, dir: &Path) -> Value {
    let items: Vec<Value> = list(db)
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            let conf = p.confidence();
            let mut v = serde_json::to_value(&p).unwrap_or(Value::Null);
            v["confidence"] = json!((conf * 100.0).round() / 100.0);
            v
        })
        .collect();
    json!({ "playbooks": items, "work_style": WorkStyle::load(dir) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(tool: &str, hint: &str, ok: bool) -> Step {
        Step {
            tool: tool.into(),
            hint: hint.into(),
            ok,
            ms: 5,
            why: String::new(),
        }
    }

    #[test]
    fn saves_finds_and_strengthens() {
        let db = Db::in_memory().unwrap();
        ensure_tables(&db).unwrap();
        let trail = vec![
            step("app_launch", "notepad", true),
            step("desktop", "read notepad", true),
            step("desktop", "act notepad: fill", true),
            step("desktop", "act notepad: key", true),
            step("run_shell", "dir", false),
        ];
        let p = save(
            &db,
            "write a shopping list in notepad and save it",
            &trail,
            None,
            "",
        )
        .unwrap();
        assert_eq!(
            p.steps,
            vec![
                "app_launch: notepad",
                "desktop: act notepad: fill",
                "desktop: act notepad: key"
            ]
        );
        assert!(!p.tools.contains(&"run_shell".to_owned()));
        let again = save(
            &db,
            "write a todo list in notepad and save it",
            &trail,
            None,
            "",
        )
        .unwrap();
        assert_eq!(again.id, p.id);
        assert_eq!(again.wins, 2);
        let hits = find(&db, "notepad list save", 3).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(
            context_block(&db, "make a list in notepad and save").contains("app_launch: notepad")
        );
        assert_eq!(
            tools_for(&db, "make a list in notepad and save")[0],
            "app_launch"
        );
        let off = update(
            &db,
            &p.id,
            Edit {
                enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!off.enabled);
        assert!(find(&db, "notepad list save", 3).unwrap().is_empty());
        assert!(delete(&db, &p.id).unwrap());
    }
}
