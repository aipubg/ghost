//! Context compaction and resume.
//!
//! Long runs outgrow the model's context. First, bulky old tool output is
//! trimmed (`compact_messages` in mod.rs). If that is not enough, the older
//! middle of the conversation is summarised by the model into a short
//! "work so far" note that replaces it; the first message and the recent
//! rounds stay as they are, and tool calls stay paired with their results.
//!
//! Background runs also save a checkpoint now and then (what was done, the
//! latest summary). If Ghost stops and the task runs again, the agent starts
//! with that note instead of from nothing, and is told to check before redoing
//! anything that changed something.

use anyhow::Result;
use rusqlite::{params, OptionalExtension};

use super::db::Db;
use super::provider::{Block, Effort, Msg, Request, Role};
use super::text::{preview, unix_ms};
use super::RunCtx;

/// Checkpoints older than this are ignored on resume.
const MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Rounds kept verbatim at the end of the conversation.
const KEEP_TAIL: usize = 6;

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS checkpoints (
                key TEXT NOT NULL,
                node TEXT NOT NULL,
                ts INTEGER NOT NULL,
                rounds INTEGER NOT NULL,
                summary TEXT NOT NULL,
                PRIMARY KEY (key, node)
            );",
        )?;
        Ok(())
    })
}

pub fn save(db: &Db, key: &str, node: &str, rounds: usize, summary: &str) {
    let _ =
        db.with(|c| {
            c.execute(
            "INSERT INTO checkpoints (key, node, ts, rounds, summary) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(key, node) DO UPDATE SET ts = ?3, rounds = ?4, summary = ?5",
            params![key, node, unix_ms(), rounds as i64, preview_keep_lines(summary, 6000)],
        )?;
            Ok(())
        });
}

pub fn load(db: &Db, key: &str, node: &str) -> Option<(String, i64)> {
    db.with(|c| {
        Ok(c.query_row(
            "SELECT summary, ts FROM checkpoints WHERE key = ?1 AND node = ?2 AND ts > ?3",
            params![key, node, unix_ms() - MAX_AGE_MS],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?)
    })
    .ok()
    .flatten()
}

pub fn clear(db: &Db, key: &str, node: &str) {
    let _ = db.with(|c| {
        c.execute(
            "DELETE FROM checkpoints WHERE key = ?1 AND node = ?2",
            params![key, node],
        )?;
        Ok(())
    });
}

/// Drop checkpoints nobody will resume.
pub fn prune(db: &Db) {
    let _ = db.with(|c| {
        c.execute(
            "DELETE FROM checkpoints WHERE ts < ?1",
            [unix_ms() - MAX_AGE_MS],
        )?;
        Ok(())
    });
}

/// Cut to `max` chars but keep whole lines (unlike `preview`, which flattens them).
fn preview_keep_lines(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max).collect();
    if let Some(i) = out.rfind('\n') {
        out.truncate(i);
    }
    out.push_str("\n…");
    out
}

pub fn block_chars(b: &Block) -> usize {
    match b {
        Block::Text(t) => t.len(),
        Block::ToolResult { text, .. } => text.len(),
        Block::ToolUse { input, .. } => input.to_string().len(),
        Block::Image(i) => i.data_b64.len() / 8,
    }
}

pub fn total_chars(messages: &[Msg]) -> usize {
    messages
        .iter()
        .flat_map(|m| m.blocks.iter())
        .map(block_chars)
        .sum()
}

/// The steps taken so far, from the run's trail (no model call needed).
pub fn trail_note(trail: &[super::patterns::Step]) -> String {
    if trail.is_empty() {
        return String::new();
    }
    let mut s = String::from("Tool steps already taken (✓ worked, ✗ failed):\n");
    let skip = trail.len().saturating_sub(40);
    if skip > 0 {
        s.push_str(&format!("… {skip} earlier steps\n"));
    }
    for st in &trail[skip..] {
        s.push_str(&format!(
            "{} {}{}\n",
            if st.ok { "✓" } else { "✗" },
            st.tool,
            if st.hint.is_empty() {
                String::new()
            } else {
                format!(" ({})", preview(&st.hint, 80))
            }
        ));
    }
    s
}

/// Where the middle can be cut: an assistant message, so the kept part still alternates
/// user → assistant and every tool result keeps its tool call.
fn cut_point(messages: &[Msg]) -> Option<usize> {
    let limit = messages.len().saturating_sub(KEEP_TAIL);
    (2..limit)
        .rev()
        .find(|&i| messages[i].role == Role::Assistant)
}

fn transcript(messages: &[Msg]) -> String {
    let mut out = String::new();
    for m in messages {
        for b in &m.blocks {
            let line = match b {
                Block::Text(t) => format!(
                    "{}: {}",
                    if m.role == Role::User {
                        "User/context"
                    } else {
                        "Assistant"
                    },
                    preview(t, 1500)
                ),
                Block::ToolUse { name, input, .. } => {
                    format!("Called {name} {}", preview(&input.to_string(), 300))
                }
                Block::ToolResult { text, is_error, .. } => {
                    format!(
                        "{} {}",
                        if *is_error { "Error:" } else { "Result:" },
                        preview(text, 700)
                    )
                }
                Block::Image(_) => "[screenshot]".to_owned(),
            };
            out.push_str(&line);
            out.push('\n');
        }
        if out.len() > 60_000 {
            out.push_str("… (older part cut)\n");
            break;
        }
    }
    out
}

const SUMMARY_PROMPT: &str = "You are compressing the working history of an AI agent so it can continue its task with less context. \
Write a compact note with these headings:\n\
Done so far — each completed step and its verified result (exact names, paths, ids, URLs, numbers).\n\
Changed outside Ghost — anything sent, posted, written, deleted or clicked, so it is not done twice.\n\
Found out — facts the rest of the task needs.\n\
Still to do — the remaining steps.\n\
Open problems — errors not yet solved.\n\
Keep exact values; leave out chatter and anything already irrelevant. Plain text, under 500 words.";

/// When trimming was not enough, replace the older middle with a model-written summary.
/// Returns the summary when it compacted.
pub async fn summarize_if_needed(
    ctx: &RunCtx,
    messages: &mut Vec<Msg>,
    budget_chars: usize,
) -> Result<Option<String>> {
    if total_chars(messages) <= budget_chars {
        return Ok(None);
    }
    let Some(cut) = cut_point(messages) else {
        return Ok(None);
    };
    let history = transcript(&messages[1..cut]);
    let prompt = format!(
        "## Agent's task\n{}\n\n## History to compress\n{history}",
        preview(&ctx.request, 1500)
    );
    let msgs = [Msg::user_text(prompt)];
    let req = Request {
        system: SUMMARY_PROMPT,
        messages: &msgs,
        tools: &[],
        max_tokens: 2_000,
        effort: Effort::Low,
        agent_model: false,
    };
    let resp = super::complete(ctx, &req, false).await?;
    let summary = resp.text();
    if summary.trim().is_empty() {
        return Ok(None);
    }
    messages.drain(1..cut);
    // A previous summary in the first message is replaced, not stacked.
    let first = &mut messages[0].blocks;
    first.retain(|b| !matches!(b, Block::Text(t) if t.starts_with(SUMMARY_HEAD)));
    first.push(Block::Text(format!("{SUMMARY_HEAD}\n{summary}")));
    Ok(Some(summary))
}

pub const SUMMARY_HEAD: &str = "## Work so far (older steps were summarised to save space)";

/// The note an agent starts with when a stopped background run is picked up again.
pub fn resume_block(db: &Db, key: &str, node: &str) -> String {
    match load(db, key, node) {
        Some((summary, ts)) => format!(
            "\n## Picking up an earlier attempt\nThis task was already partly done before Ghost stopped ({}). \
             Notes from that attempt:\n{summary}\n\nContinue from here. Before repeating anything that sends, posts, \
             writes or deletes, check whether it already happened.\n",
            chrono::DateTime::from_timestamp_millis(ts)
                .map(|d| d.with_timezone(&chrono::Local).format("%d %b %H:%M").to_string())
                .unwrap_or_default()
        ),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asst() -> Msg {
        Msg {
            role: Role::Assistant,
            blocks: vec![Block::Text("a".into())],
            raw: None,
        }
    }

    #[test]
    fn cut_keeps_pairs_and_tail() {
        let mut m = vec![Msg::user_text("task")];
        for _ in 0..8 {
            m.push(asst());
            m.push(Msg::user_text("result"));
        }
        let cut = cut_point(&m).unwrap();
        assert_eq!(m[cut].role, Role::Assistant);
        assert!(m.len() - cut >= KEEP_TAIL);
        assert!(
            cut_point(&m[..5]).is_none(),
            "short conversations are left alone"
        );
    }

    #[test]
    fn checkpoint_round_trip() {
        let db = Db::in_memory().unwrap();
        save(&db, "k", "assistant", 6, "Done: wrote a.txt");
        assert!(resume_block(&db, "k", "assistant").contains("wrote a.txt"));
        save(&db, "k", "assistant", 9, "Done: wrote a.txt and b.txt");
        assert!(load(&db, "k", "assistant").unwrap().0.contains("b.txt"));
        clear(&db, "k", "assistant");
        assert!(resume_block(&db, "k", "assistant").is_empty());
    }
}
