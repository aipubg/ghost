//! Computer-use learning memory: a specialist memory just for mouse, keyboard
//! and window control.
//!
//! Every desktop action an agent takes is logged raw — the tool, the method it
//! chose (a grid cell, a UIA control name, raw pixels, the Windows key…), the
//! app in front, what the agent was trying to do, and whether it landed right
//! or missed. Wrong clicks are kept too; they are the material to learn from.
//!
//! On startup, and whenever enough new actions pile up, a model refines that raw
//! log into a few compact lessons: facts about this PC (where the taskbar is),
//! which method works for which app, and mistakes to stop repeating. Those
//! lessons are injected back into the computer-use context, so the mouse and
//! keyboard control gets better over time on its own, without the user teaching
//! it each time.

use anyhow::Result;
use rusqlite::params;
use serde_json::Value;

use super::db::Db;
use super::provider::{Effort, Msg, Provider, Request};
use super::text::{preview, sha256_hex, unix_ms};

/// Refine once this many new raw actions have accumulated.
const REFINE_EVERY: i64 = 60;
/// Keep at most this many raw actions.
const MAX_EVENTS: i64 = 4000;
/// Lessons injected into a prompt at once.
const CONTEXT_LESSONS: usize = 10;

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS motor_events (
                id INTEGER PRIMARY KEY,
                ts INTEGER NOT NULL,
                tool TEXT NOT NULL,
                method TEXT NOT NULL,
                app TEXT NOT NULL,
                target TEXT NOT NULL,
                intent TEXT NOT NULL,
                ok INTEGER NOT NULL,
                detail TEXT NOT NULL,
                refined INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS motor_events_refined ON motor_events(refined, ts);
            CREATE TABLE IF NOT EXISTS motor_lessons (
                id INTEGER PRIMARY KEY,
                ts INTEGER NOT NULL,
                kind TEXT NOT NULL,
                app TEXT NOT NULL,
                lesson TEXT NOT NULL,
                hits INTEGER NOT NULL DEFAULT 1,
                hash TEXT NOT NULL UNIQUE
            );
            CREATE INDEX IF NOT EXISTS motor_lessons_rank ON motor_lessons(hits, ts);",
        )?;
        Ok(())
    })
}

/// How the agent aimed this action — the thing that most often decides a hit or a miss.
fn method(tool: &str, input: &Value) -> String {
    match tool {
        "desktop" => match input["action"]
            .as_str()
            .unwrap_or("read")
            .to_ascii_lowercase()
            .as_str()
        {
            "click_at" => "pixels".into(),
            "act" => {
                let steps = input["steps"].as_array().cloned().unwrap_or_default();
                let does = |d: &[&str]| {
                    steps
                        .iter()
                        .any(|s| s["do"].as_str().is_some_and(|x| d.contains(&x)))
                };
                let win_key = steps.iter().any(|s| {
                    s["keys"]
                        .as_str()
                        .is_some_and(|k| k.to_ascii_lowercase().contains("win"))
                });
                if win_key {
                    "windows-key".into()
                } else if does(&[
                    "click",
                    "double_click",
                    "right_click",
                    "fill",
                    "focus",
                    "toggle",
                    "select",
                    "expand",
                    "collapse",
                    "drag",
                ]) {
                    "numbered-control".into()
                } else if does(&["key", "keys", "press"]) {
                    "shortcut".into()
                } else if does(&["type"]) {
                    "keyboard".into()
                } else {
                    "act".into()
                }
            }
            other => other.to_owned(),
        },
        "focus_window" | "place_window" | "window_control" => "window".into(),
        _ => "other".into(),
    }
}

fn target_desc(tool: &str, input: &Value) -> String {
    for key in [
        "cell",
        "target",
        "window",
        "app",
        "keys",
        "key",
        "placement",
        "title",
    ] {
        if let Some(s) = input[key].as_str().filter(|s| !s.trim().is_empty()) {
            return format!("{key}={s}");
        }
    }
    if input["mark"].is_u64() {
        return format!("mark={}", input["mark"]);
    }
    if let (Some(x), Some(y)) = (input["x"].as_f64(), input["y"].as_f64()) {
        return format!("x={x:.0},y={y:.0}");
    }
    tool.to_owned()
}

/// The process name of the window in front (not Ghost), for per-app lessons.
pub fn front_app() -> String {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let me = std::process::id();
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
    }
    let windows = crate::window_mgmt::list_windows();
    if pid != 0 && pid != me {
        if let Some(w) = windows.iter().find(|w| w.pid == pid) {
            return w.process_name.to_lowercase();
        }
    }
    windows
        .into_iter()
        .find(|w| w.pid != me && !w.title.trim().is_empty())
        .map(|w| w.process_name.to_lowercase())
        .unwrap_or_default()
}

/// Record one desktop action, right or wrong.
pub fn record(db: &Db, tool: &str, input: &Value, intent: &str, ok: bool, detail: &str) {
    if !input.is_object() {
        return;
    }
    let _ = db.with(|c| {
        c.execute(
            "INSERT INTO motor_events (ts, tool, method, app, target, intent, ok, detail) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                unix_ms(),
                tool,
                method(tool, input),
                front_app(),
                preview(&target_desc(tool, input), 120),
                preview(intent, 160),
                i64::from(ok),
                preview(detail, 300),
            ],
        )?;
        Ok(())
    });
}

/// Live facts about this screen (recomputed each time, so changing the layout can't make them stale).
pub fn env_facts() -> String {
    let (sw, sh) = crate::window_mgmt::screen_size();
    let [wx, wy, ww, _wh] = crate::window_mgmt::work_area();
    let edge = if wx > 0 {
        "left"
    } else if wx + ww < sw {
        "right"
    } else if wy > 0 {
        "top"
    } else {
        "bottom"
    };
    let (_, _, vw, vh) = crate::screen::virtual_screen_rect();
    let multi = if vw > sw + 8 || vh > sh + 8 {
        " Multiple monitors are in use."
    } else {
        ""
    };
    format!(
        "This PC's taskbar is on the {edge} edge (primary screen {sw}x{sh}).{multi} \
         To open the Start menu press the Windows key — never hunt for the Start button with the mouse, \
         and don't assume the taskbar is at the bottom."
    )
}

/// Lessons and live facts to put in the computer-use context.
pub fn context_block(db: &Db, app: &str) -> String {
    let app = app.trim().to_lowercase();
    let lessons: Vec<String> = db
        .with(|c| {
            // App-specific lessons first, then general ones, best-proven first.
            let mut st = c.prepare(
                "SELECT lesson FROM motor_lessons WHERE app = '' OR app = ?1 \
                 ORDER BY (app = ?1) DESC, hits DESC, ts DESC LIMIT ?2",
            )?;
            let rows = st.query_map(params![app, CONTEXT_LESSONS as i64], |r| {
                r.get::<_, String>(0)
            })?;
            Ok(rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();
    let mut out = format!("\n## Screen & input facts\n{}\n", env_facts());
    if !lessons.is_empty() {
        out.push_str("Learned from past mouse/keyboard attempts (apply these):\n");
        for l in lessons {
            out.push_str(&format!("- {l}\n"));
        }
    }
    out
}

fn pending(db: &Db) -> i64 {
    db.with(|c| {
        Ok(c.query_row(
            "SELECT COUNT(*) FROM motor_events WHERE refined = 0",
            [],
            |r| r.get(0),
        )?)
    })
    .unwrap_or(0)
}

/// Refine raw actions into compact lessons if enough have piled up (or `force`).
pub async fn maybe_refine(shared: &std::sync::Arc<super::Shared>, force: bool) {
    if !force && pending(&shared.db) < REFINE_EVERY {
        return;
    }
    let provider = match shared.provider(&shared.cfg()) {
        Ok(p) if p.name() != "scripted" => p,
        _ => return,
    };
    if let Err(e) = refine(&shared.db, provider.as_ref()).await {
        tracing::warn!("motor refine: {e:#}");
    }
    prune(&shared.db);
}

const REFINE_SYSTEM: &str = "You improve an AI agent's mouse and keyboard control by turning a raw log of its \
past desktop actions into a few durable lessons. You are given actions it took, each with the method it used \
(grid-cell, grid-subcell, numbered-control, uia-target, uia-tree, pixels, windows-key, keyboard, window…), the \
app in front, what it was trying to do, whether it succeeded, and a note. \
Extract AT MOST 12 lessons as a JSON array. Each item: {\"kind\":\"env\"|\"method\"|\"mistake\", \
\"app\":\"process name or empty for general\", \"lesson\":\"one short imperative sentence\"}. \
Prefer concrete, reusable rules: which method works for which app, repeated misses and how to avoid them \
(e.g. prefer the Windows key / a UIA control name over raw pixels), and environment facts. \
No coordinates, no timestamps, no fluff. JSON only.";

async fn refine(db: &Db, provider: &dyn Provider) -> Result<()> {
    let rows: Vec<(i64, String)> = db.with(|c| {
        let mut st = c.prepare(
            "SELECT id, tool || ' [' || method || '] app=' || app || ' ' || target || \
             ' intent=' || intent || (CASE ok WHEN 1 THEN ' OK ' ELSE ' MISS ' END) || detail \
             FROM motor_events WHERE refined = 0 ORDER BY ts DESC LIMIT 300",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })?;
    if rows.is_empty() {
        return Ok(());
    }
    let max_id = rows.iter().map(|(id, _)| *id).max().unwrap_or(0);
    let log = rows
        .iter()
        .map(|(_, l)| l.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let prompt = format!(
        "Past desktop actions (newest first):\n{}",
        preview(&log, 12_000)
    );
    let msgs = [Msg::user_text(prompt)];
    let req = Request {
        system: REFINE_SYSTEM,
        messages: &msgs,
        tools: &[],
        max_tokens: 1_500,
        effort: Effort::Low,
        agent_model: false,
    };
    let resp = provider.complete(&req).await?;
    let text = resp.text();
    let json = text
        .find('[')
        .and_then(|s| text.rfind(']').map(|e| &text[s..=e]))
        .unwrap_or("[]");
    let items: Vec<Value> = serde_json::from_str(json).unwrap_or_default();
    let now = unix_ms();
    db.with(|c| {
        for it in items.iter().take(12) {
            let lesson = it["lesson"].as_str().unwrap_or("").trim();
            if lesson.len() < 4 || lesson.len() > 300 {
                continue;
            }
            if !super::shield::injection(lesson).is_empty() {
                continue;
            }
            let kind = match it["kind"].as_str().unwrap_or("method") {
                k @ ("env" | "method" | "mistake") => k,
                _ => "method",
            };
            let app = it["app"].as_str().unwrap_or("").trim().to_lowercase();
            let hash = sha256_hex(format!("{app}\0{}", lesson.to_lowercase()).as_bytes());
            // Same lesson again just proves it: bump its weight instead of duplicating.
            c.execute(
                "INSERT INTO motor_lessons (ts, kind, app, lesson, hash) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(hash) DO UPDATE SET hits = hits + 1, ts = ?1",
                params![now, kind, app, lesson, hash],
            )?;
        }
        c.execute("UPDATE motor_events SET refined = 1 WHERE id <= ?1", [max_id])?;
        Ok(())
    })?;
    Ok(())
}

/// Keep the raw log bounded; refined rows go first.
pub fn prune(db: &Db) {
    let _ = db.with(|c| {
        c.execute(
            "DELETE FROM motor_events WHERE id IN \
             (SELECT id FROM motor_events ORDER BY refined DESC, ts ASC \
              LIMIT MAX(0, (SELECT COUNT(*) FROM motor_events) - ?1))",
            [MAX_EVENTS],
        )?;
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn method_names_match_how_the_action_aimed() {
        let act = |steps: serde_json::Value| serde_json::json!({"action": "act", "steps": steps});
        assert_eq!(
            method(
                "desktop",
                &act(serde_json::json!([{"do": "click", "id": 3}]))
            ),
            "numbered-control"
        );
        assert_eq!(
            method(
                "desktop",
                &act(serde_json::json!([{"do": "key", "keys": "win"}]))
            ),
            "windows-key"
        );
        assert_eq!(
            method(
                "desktop",
                &act(serde_json::json!([{"do": "key", "keys": "ctrl+s"}]))
            ),
            "shortcut"
        );
        assert_eq!(
            method(
                "desktop",
                &serde_json::json!({"action": "click_at", "x": 5, "y": 5})
            ),
            "pixels"
        );
        assert_eq!(
            method("desktop", &serde_json::json!({"action": "read"})),
            "read"
        );
    }

    #[test]
    fn lessons_dedup_and_bump_hits() {
        let db = Db::in_memory().unwrap();
        let now = unix_ms();
        let hash = sha256_hex(b"\0use the windows key for start");
        for _ in 0..3 {
            db.with(|c| {
                c.execute(
                    "INSERT INTO motor_lessons (ts, kind, app, lesson, hash) VALUES (?1, 'method', '', 'Use the Windows key for Start', ?2) \
                     ON CONFLICT(hash) DO UPDATE SET hits = hits + 1",
                    params![now, hash],
                )?;
                Ok(())
            })
            .unwrap();
        }
        let hits: i64 = db
            .with(|c| {
                Ok(c.query_row(
                    "SELECT hits FROM motor_lessons WHERE hash = ?1",
                    [&hash],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(hits, 3);
        assert!(context_block(&db, "explorer.exe").contains("Windows key"));
    }

    #[test]
    fn env_facts_name_the_taskbar_edge() {
        // Can't assert a specific edge in CI, but it must name one and mention the Windows key.
        let f = env_facts();
        assert!(f.contains("taskbar is on the"));
        assert!(f.contains("Windows key"));
    }
}
