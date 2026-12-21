//! Durable notifications. A notice is written to `notices` before it is shown,
//! marked shown after, and acknowledged when the user has seen it in the app.
//! After a crash, notices that were saved but never shown are shown on start.
//! A dedup key keeps a retried job from alerting twice.

use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

use super::db::Db;
use super::text::{preview, unix_ms};
use super::Sink;

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS notices (
                id INTEGER PRIMARY KEY,
                ts INTEGER NOT NULL,
                dedup TEXT UNIQUE,
                source TEXT NOT NULL,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                status TEXT NOT NULL,
                shown INTEGER,
                acked INTEGER
            );
            CREATE INDEX IF NOT EXISTS notices_status ON notices(status, ts);",
        )?;
        Ok(())
    })
}

/// Save a notice inside an existing transaction (so it commits with the job's state).
/// Returns false when the dedup key was already used.
pub fn enqueue_in(
    c: &Connection,
    source: &str,
    title: &str,
    body: &str,
    dedup: Option<&str>,
) -> Result<bool> {
    Ok(c.execute(
        "INSERT OR IGNORE INTO notices (ts, dedup, source, title, body, status) VALUES (?1, ?2, ?3, ?4, ?5, 'pending')",
        params![unix_ms(), dedup, source, preview(title, 200), preview(body, 1200)],
    )? > 0)
}

/// Show every saved notice that has not been shown yet.
pub fn deliver(db: &Db, sink: &dyn Sink) -> usize {
    let pending: Vec<(i64, String, String)> = db
        .with(|c| {
            let mut st = c.prepare(
                "SELECT id, title, body FROM notices WHERE status = 'pending' ORDER BY ts LIMIT 50",
            )?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();
    let mut shown = 0;
    for (id, title, body) in &pending {
        // Claimed before it is shown: two deliveries at once (a finished job and the start-up
        // replay, say) both read it as pending, and the user got the same reminder twice.
        let mine = db
            .with(|c| Ok(c.execute("UPDATE notices SET status = 'shown', shown = ?2 WHERE id = ?1 AND status = 'pending'", params![id, unix_ms()])? == 1))
            .unwrap_or(false);
        if mine {
            sink.notify(title, body);
            shown += 1;
        }
    }
    shown
}

/// Save and show a notice (the usual path for background work).
pub fn notify(
    db: &Db,
    sink: &dyn Sink,
    source: &str,
    title: &str,
    body: &str,
    dedup: Option<&str>,
) {
    match db.with(|c| enqueue_in(c, source, title, body, dedup)) {
        Ok(true) => {
            deliver(db, sink);
        }
        Ok(false) => {}
        Err(e) => {
            // Never lose the message because the database is busy.
            tracing::warn!("notice not saved: {e:#}");
            sink.notify(title, body);
        }
    }
}

/// `notify` without a dedup key.
pub fn say(db: &Db, sink: &dyn Sink, source: &str, title: &str, body: &str) {
    notify(db, sink, source, title, body, None)
}

pub fn recent(db: &Db, limit: usize) -> Vec<Value> {
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT id, ts, source, title, body, status FROM notices ORDER BY ts DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "ts": r.get::<_, i64>(1)?,
                "source": r.get::<_, String>(2)?,
                "title": r.get::<_, String>(3)?,
                "body": r.get::<_, String>(4)?,
                "status": r.get::<_, String>(5)?,
            }))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
    .unwrap_or_default()
}

pub fn unread(db: &Db) -> i64 {
    db.with(|c| {
        Ok(c.query_row(
            "SELECT COUNT(*) FROM notices WHERE status != 'acked'",
            [],
            |r| r.get(0),
        )?)
    })
    .unwrap_or(0)
}

/// The user has seen these (all when `id` is None).
pub fn ack(db: &Db, id: Option<i64>) -> Result<usize> {
    db.with(|c| {
        Ok(match id {
            Some(id) => c.execute(
                "UPDATE notices SET status = 'acked', acked = ?2 WHERE id = ?1",
                params![id, unix_ms()],
            )?,
            None => c.execute(
                "UPDATE notices SET status = 'acked', acked = ?1 WHERE status != 'acked'",
                [unix_ms()],
            )?,
        })
    })
}

/// Keep the table small: acknowledged notices older than 30 days go.
pub fn prune(db: &Db) {
    let _ = db.with(|c| {
        c.execute(
            "DELETE FROM notices WHERE status = 'acked' AND ts < ?1",
            [unix_ms() - 30 * 24 * 60 * 60 * 1000],
        )?;
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Rec(Mutex<Vec<String>>);
    impl Sink for Rec {
        fn line(&self, _: &str) {}
        fn notify(&self, title: &str, _body: &str) {
            self.0.lock().unwrap().push(title.to_owned());
        }
    }

    #[test]
    fn saved_before_shown_replayed_once_and_deduplicated() {
        let db = Db::in_memory().unwrap();
        let sink = Rec::default();
        // Saved, then the app "crashed" before showing it.
        db.with(|c| enqueue_in(c, "monitor", "Price dropped", "now 99", Some("m1:abc")))
            .unwrap();
        assert_eq!(deliver(&db, &sink), 1, "replayed on start");
        assert_eq!(deliver(&db, &sink), 0, "shown only once");
        notify(
            &db,
            &sink,
            "monitor",
            "Price dropped",
            "now 99",
            Some("m1:abc"),
        );
        assert_eq!(
            sink.0.lock().unwrap().len(),
            1,
            "same dedup key never alerts twice"
        );
        notify(&db, &sink, "task", "Done", "ok", None);
        assert_eq!(sink.0.lock().unwrap().len(), 2);
        assert_eq!(unread(&db), 2);
        ack(&db, None).unwrap();
        assert_eq!(unread(&db), 0);
    }
}
