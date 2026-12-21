//! One registry for everything Ghost runs: chat turns, background tasks,
//! routines, voice hand-offs, inbound events and helper agents.
//!
//! Every run gets an id, an optional parent, a kind, a deadline and a
//! cancellation token derived from its parent (or from the process-wide root).
//! Cancelling a run cancels its children; shutdown cancels the root. Runs are
//! written to `runs` in agent.db, so a run that was still going when Ghost
//! stopped is shown as interrupted after a restart instead of vanishing.
//! Stopping never undoes effects that already happened.

use anyhow::Result;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use super::db::Db;
use super::text::{preview, unix_ms};
use super::Shared;

struct Live {
    parent: Option<String>,
    kind: String,
    title: String,
    started: i64,
    deadline: Option<i64>,
    token: CancellationToken,
}

fn live() -> &'static Mutex<HashMap<String, Live>> {
    static L: OnceLock<Mutex<HashMap<String, Live>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// The token every run descends from; cancelled once at shutdown.
pub fn root() -> &'static CancellationToken {
    static R: OnceLock<CancellationToken> = OnceLock::new();
    R.get_or_init(CancellationToken::new)
}

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS runs (
                id TEXT PRIMARY KEY,
                parent TEXT,
                kind TEXT NOT NULL,
                title TEXT NOT NULL,
                status TEXT NOT NULL,
                started INTEGER NOT NULL,
                ended INTEGER,
                deadline INTEGER,
                detail TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS runs_started ON runs(started);",
        )?;
        Ok(())
    })
}

/// A started run. Finish it with `finish`; dropping it unfinished records it as interrupted.
pub struct RunHandle {
    pub id: String,
    pub token: CancellationToken,
    deadline: Option<i64>,
    shared: Option<Arc<Shared>>,
    done: bool,
}

pub struct Start<'a> {
    pub kind: &'a str,
    pub title: &'a str,
    /// Parent run id; its token is the parent of this run's token.
    pub parent: Option<&'a str>,
    /// Token to derive from when there is no registered parent (else the root).
    pub parent_token: Option<&'a CancellationToken>,
    pub deadline: Option<Duration>,
}

/// Register a run and give it a token that its parent (or shutdown) can cancel.
pub fn start(shared: Option<&Arc<Shared>>, s: Start) -> RunHandle {
    let id = uuid::Uuid::new_v4().simple().to_string()[..16].to_owned();
    let now = unix_ms();
    let deadline = s.deadline.map(|d| now + d.as_millis() as i64);
    let token = {
        let reg = live().lock().unwrap_or_else(|p| p.into_inner());
        match s.parent.and_then(|p| reg.get(p)) {
            Some(parent) => parent.token.child_token(),
            None => s.parent_token.unwrap_or(root()).child_token(),
        }
    };
    let title = preview(s.title, 160);
    live().lock().unwrap_or_else(|p| p.into_inner()).insert(
        id.clone(),
        Live {
            parent: s.parent.map(str::to_owned),
            kind: s.kind.to_owned(),
            title: title.clone(),
            started: now,
            deadline,
            token: token.clone(),
        },
    );
    if let Some(sh) = shared {
        let _ = sh.db.with(|c| {
            c.execute(
                "INSERT INTO runs (id, parent, kind, title, status, started, deadline) VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?6)",
                params![id, s.parent, s.kind, title, now, deadline],
            )?;
            Ok(())
        });
    }
    RunHandle {
        id,
        token,
        deadline,
        shared: shared.cloned(),
        done: false,
    }
}

impl RunHandle {
    /// Record how the run ended: "completed", "failed", "cancelled", "timed_out" or "interrupted".
    pub fn finish(mut self, status: &str, detail: &str) {
        self.close(status, detail);
    }

    fn close(&mut self, status: &str, detail: &str) {
        if self.done {
            return;
        }
        self.done = true;
        live()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.id);
        if let Some(sh) = &self.shared {
            let _ = sh.db.with(|c| {
                c.execute(
                    "UPDATE runs SET status = ?2, ended = ?3, detail = ?4 WHERE id = ?1",
                    params![self.id, status, unix_ms(), preview(detail, 400)],
                )?;
                Ok(())
            });
        }
    }

    /// Run `fut` until it ends, the run is cancelled, or its deadline passes.
    pub async fn bounded<T>(&self, fut: impl Future<Output = Result<T>>) -> Result<T> {
        let wait = self
            .deadline
            .map(|d| Duration::from_millis((d - unix_ms()).max(0) as u64))
            .unwrap_or(Duration::from_secs(60 * 60 * 24 * 365));
        tokio::select! {
            r = fut => r,
            _ = self.token.cancelled() => Err(anyhow::anyhow!("stopped")),
            _ = tokio::time::sleep(wait) => {
                self.token.cancel();
                Err(anyhow::anyhow!("took longer than its time limit and was stopped"))
            }
        }
    }

    /// Finish from a result: completed, cancelled, timed out or failed.
    pub fn finish_with<T>(self, r: &Result<T>) {
        let (status, detail) = match r {
            Ok(_) => ("completed", String::new()),
            Err(e) => {
                let msg = format!("{e:#}");
                let status = if msg.contains("time limit") {
                    "timed_out"
                } else if self.token.is_cancelled() {
                    "cancelled"
                } else {
                    "failed"
                };
                (status, msg)
            }
        };
        self.finish(status, &detail);
    }
}

impl Drop for RunHandle {
    fn drop(&mut self) {
        if !self.done {
            let status = if self.token.is_cancelled() {
                "cancelled"
            } else {
                "interrupted"
            };
            self.close(status, "");
        }
    }
}

/// Cancel a run and everything it started. Returns false when no such run is live.
pub fn cancel(id: &str) -> bool {
    let reg = live().lock().unwrap_or_else(|p| p.into_inner());
    match reg.get(id) {
        Some(r) => {
            r.token.cancel();
            true
        }
        None => false,
    }
}

/// Cancel every live run (shutdown, or "stop everything").
pub fn cancel_all() -> usize {
    let reg = live().lock().unwrap_or_else(|p| p.into_inner());
    for r in reg.values() {
        r.token.cancel();
    }
    reg.len()
}

/// After a restart: runs that were still going when Ghost stopped are interrupted.
pub fn recover(db: &Db) -> Result<usize> {
    db.with(|c| {
        Ok(c.execute(
            "UPDATE runs SET status = 'interrupted', ended = ?1, \
             detail = 'Ghost stopped while this was running. Check what it already did before running it again.' \
             WHERE status = 'running'",
            [unix_ms()],
        )?)
    })
}

/// Live runs (for the Tasks page and `list_runs`).
pub fn live_json() -> Vec<Value> {
    let reg = live().lock().unwrap_or_else(|p| p.into_inner());
    let now = unix_ms();
    let mut v: Vec<Value> = reg
        .iter()
        .map(|(id, r)| {
            json!({
                "id": id,
                "parent": r.parent,
                "kind": r.kind,
                "title": r.title,
                "started": r.started,
                "running_ms": now - r.started,
                "deadline": r.deadline,
                "stopping": r.token.is_cancelled(),
            })
        })
        .collect();
    v.sort_by_key(|r| r["started"].as_i64().unwrap_or(0));
    v
}

/// Recently ended runs that need a look: interrupted, timed out or failed.
pub fn recent_problems(db: &Db, limit: usize) -> Vec<Value> {
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT id, kind, title, status, started, ended, detail FROM runs \
             WHERE status IN ('interrupted', 'timed_out', 'failed', 'blocked', 'waiting_for_user', 'incomplete') ORDER BY started DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "kind": r.get::<_, String>(1)?,
                "title": r.get::<_, String>(2)?,
                "status": r.get::<_, String>(3)?,
                "started": r.get::<_, i64>(4)?,
                "ended": r.get::<_, Option<i64>>(5)?,
                "detail": r.get::<_, String>(6)?,
            }))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn parent_cancel_reaches_children_and_deadline_stops() {
        let parent = start(
            None,
            Start {
                kind: "task",
                title: "parent",
                parent: None,
                parent_token: None,
                deadline: None,
            },
        );
        let child = start(
            None,
            Start {
                kind: "helper",
                title: "child",
                parent: Some(&parent.id),
                parent_token: None,
                deadline: None,
            },
        );
        assert!(cancel(&parent.id));
        assert!(child.token.is_cancelled(), "child stops with its parent");
        let r: Result<()> = child.bounded(async { Ok(()) }).await;
        assert!(r.is_ok() || child.token.is_cancelled());
        drop(child);
        drop(parent);
        let slow = start(
            None,
            Start {
                kind: "operator",
                title: "slow",
                parent: None,
                parent_token: None,
                deadline: Some(Duration::from_millis(30)),
            },
        );
        let r: Result<()> = slow
            .bounded(async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Ok(())
            })
            .await;
        assert!(r.unwrap_err().to_string().contains("time limit"));
        assert!(slow.token.is_cancelled());
    }

    #[test]
    fn restart_marks_running_as_interrupted() {
        let db = Db::in_memory().unwrap();
        db.with(|c| {
            c.execute("INSERT INTO runs (id, kind, title, status, started) VALUES ('a', 'task', 't', 'running', 1)", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(recover(&db).unwrap(), 1);
        assert_eq!(recent_problems(&db, 5)[0]["status"], "interrupted");
    }
}
