//! Questions from background tasks that survive a restart.
//!
//! A background task can't wait on a chat prompt: nobody may be there, and
//! Ghost may close. When a queued task needs the user's answer, the question
//! is saved, the task is parked as `blocked` (its schedule is kept), and the
//! user is notified. Answering puts the answer into the task's instructions
//! and queues it again; its saved checkpoint lets it carry on from where it
//! stopped instead of starting over.

use anyhow::{bail, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::db::Db;
use super::text::{preview, unix_ms};

/// Marker in the error that ends a turn parked for an answer.
pub const NEEDS_INPUT: &str = "needs your answer before it can continue";
/// Prefix of an answer appended to a task's prompt (`actions::run_key` ignores it).
pub const ANSWER_MARK: &str = "\n\n[Answer from the user";

tokio::task_local! {
    static TASK_ID: String;
}

/// Run `f` as queued task `id`, so a question inside it can park the task.
pub async fn in_task<F: std::future::Future>(id: String, f: F) -> F::Output {
    TASK_ID.scope(id, f).await
}

pub fn current_task() -> Option<String> {
    TASK_ID.try_with(|t| t.clone()).ok()
}

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS task_questions (
                id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL,
                ts INTEGER NOT NULL,
                question TEXT NOT NULL,
                answer TEXT,
                status TEXT NOT NULL,
                answered INTEGER
            );
            CREATE INDEX IF NOT EXISTS task_questions_task ON task_questions(task_id, status);",
        )?;
        Ok(())
    })
}

/// Save a question for a task. One open question per task: a newer one replaces it.
pub fn park(db: &Db, task_id: &str, question: &str) -> Result<String> {
    let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
    db.with(|c| {
        let tx = c.transaction()?;
        tx.execute(
            "UPDATE task_questions SET status = 'replaced' WHERE task_id = ?1 AND status = 'open'",
            [task_id],
        )?;
        tx.execute(
            "INSERT INTO task_questions (id, task_id, ts, question, status) VALUES (?1, ?2, ?3, ?4, 'open')",
            params![id, task_id, unix_ms(), preview(question, 1500)],
        )?;
        tx.commit()?;
        Ok(())
    })?;
    Ok(id)
}

/// The open question of a task, if it has one.
pub fn pending_for(db: &Db, task_id: &str) -> Option<String> {
    db.with(|c| {
        Ok(c.query_row(
            "SELECT question FROM task_questions WHERE task_id = ?1 AND status = 'open' ORDER BY ts DESC LIMIT 1",
            [task_id],
            |r| r.get::<_, String>(0),
        )
        .optional()?)
    })
    .ok()
    .flatten()
}

/// Park the running task: `blocked`, lease released, schedule kept.
pub fn block_task(db: &Db, task_id: &str, lease: &str, question: &str) -> Result<bool> {
    let now = unix_ms();
    db.with(|c| {
        Ok(c.execute(
            "UPDATE tasks SET status = 'blocked', lease = NULL, lease_until = NULL, \
             result = ?3, error = NULL, updated_at = ?4 WHERE id = ?1 AND lease = ?2 AND status = 'running'",
            params![task_id, lease, format!("Waiting for your answer: {}", preview(question, 300)), now],
        )? > 0)
    })
}

/// The user answered: record it, add it to the task's instructions and queue the task to run now.
pub fn answer(db: &Db, id: &str, text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        bail!("the answer is empty");
    }
    let now = unix_ms();
    db.with(|c| {
        let tx = c.transaction()?;
        let row: Option<(String, String)> = tx
            .query_row(
                "SELECT task_id, question FROM task_questions WHERE id = ?1 AND status = 'open'",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((task_id, question)) = row else {
            bail!("that question was already answered or is no longer open");
        };
        tx.execute(
            "UPDATE task_questions SET status = 'answered', answer = ?2, answered = ?3 WHERE id = ?1",
            params![id, text, now],
        )?;
        let note = format!("{ANSWER_MARK} to: {}] {}", preview(&question, 300), preview(text, 2000));
        let n = tx.execute(
            "UPDATE tasks SET prompt = prompt || ?2, status = 'queued', next_run_at = NULL, failures = 0, updated_at = ?3 \
             WHERE id = ?1 AND status = 'blocked'",
            params![task_id, note, now],
        )?;
        if n == 0 {
            bail!("that task is no longer waiting (it was cancelled or already changed)");
        }
        tx.commit()?;
        Ok(task_id)
    })
}

/// Open questions for the Tasks page.
pub fn open(db: &Db) -> Vec<Value> {
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT q.id, q.task_id, q.ts, q.question, COALESCE(t.title, '') FROM task_questions q \
             LEFT JOIN tasks t ON t.id = q.task_id WHERE q.status = 'open' ORDER BY q.ts DESC LIMIT 30",
        )?;
        let rows = st.query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "task_id": r.get::<_, String>(1)?,
                "ts": r.get::<_, i64>(2)?,
                "question": r.get::<_, String>(3)?,
                "title": r.get::<_, String>(4)?,
            }))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
    .unwrap_or_default()
}

/// A cancelled task's question is closed with it.
pub fn close_for(db: &Db, task_id: &str) {
    let _ = db.with(|c| {
        c.execute(
            "UPDATE task_questions SET status = 'closed' WHERE task_id = ?1 AND status = 'open'",
            [task_id],
        )?;
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parked_task_resumes_with_the_answer() {
        let db = Db::in_memory().unwrap();
        let t = super::super::tasks::create(
            &db,
            "agent",
            "Book table",
            "Book a table for Friday",
            Some(3600),
            "{}",
        )
        .unwrap();
        let claim = super::super::tasks::claim(&db, unix_ms() + 1, 60_000)
            .unwrap()
            .unwrap();
        assert_eq!(claim.task.id, t.id);
        let q = park(&db, &t.id, "Which restaurant?").unwrap();
        assert!(block_task(&db, &t.id, &claim.lease, "Which restaurant?").unwrap());
        assert_eq!(
            pending_for(&db, &t.id).as_deref(),
            Some("Which restaurant?")
        );
        assert_eq!(open(&db).len(), 1);
        answer(&db, &q, "Olive Garden").unwrap();
        let after = super::super::tasks::get(&db, &t.id).unwrap().unwrap();
        assert_eq!(after.status, "queued");
        assert_eq!(after.interval_secs, Some(3600), "the schedule is kept");
        assert!(after.prompt.contains("Olive Garden"));
        assert!(answer(&db, &q, "again").is_err(), "one answer per question");
        assert_eq!(
            super::super::actions::run_key(&after.prompt),
            super::super::actions::run_key("Book a table for Friday"),
            "the same job before and after the answer"
        );
    }
}
