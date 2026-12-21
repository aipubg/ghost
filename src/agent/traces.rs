//! Traces: a record of every agent run (idea from OpenJarvis' trace collector,
//! written for Ghost). Each run keeps when it ran, how long it took, whether it
//! worked, its tokens, and each tool call with its duration and outcome. The
//! Traces page reads them back as a timeline plus per-tool statistics.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::db::Db;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolStep {
    pub tool: String,
    pub ok: bool,
    pub ms: u64,
    /// What went wrong, in short; empty when it worked.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// The steps of a run as they are kept. `private`: the user does not want what was said
/// written down, and an error can repeat it.
pub fn steps(trail: &[super::patterns::Step], private: bool) -> Vec<ToolStep> {
    trail
        .iter()
        .map(|s| ToolStep {
            tool: s.tool.clone(),
            ok: s.ok,
            ms: s.ms,
            why: if private {
                String::new()
            } else {
                s.why.clone()
            },
        })
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Trace {
    #[serde(default)]
    pub id: i64,
    pub ts: i64,
    /// Short, secret-free preview of the request.
    pub request: String,
    pub workflow: String,
    /// "chat" | "background" | "operator:<id>"
    pub source: String,
    pub ms: u64,
    pub ok: bool,
    pub error: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub steps: Vec<ToolStep>,
}

const KEEP: i64 = 2_000;

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS ghost_traces (
                id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, request TEXT NOT NULL, workflow TEXT NOT NULL,
                source TEXT NOT NULL, ms INTEGER NOT NULL, ok INTEGER NOT NULL, error TEXT NOT NULL,
                input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, steps TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS ghost_traces_ts ON ghost_traces(ts);",
        )?;
        Ok(())
    })
}

/// Save a trace and keep only the newest few thousand.
pub fn record(db: &Db, t: &Trace) -> Result<()> {
    let steps = serde_json::to_string(&t.steps)?;
    let request: String = t.request.chars().take(240).collect();
    let error: String = t.error.chars().take(400).collect();
    db.with(|c| {
        c.execute(
            "INSERT INTO ghost_traces (ts, request, workflow, source, ms, ok, error, input_tokens, output_tokens, steps)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![t.ts, request, t.workflow, t.source, t.ms as i64, t.ok as i64, error, t.input_tokens as i64, t.output_tokens as i64, steps],
        )?;
        c.execute("DELETE FROM ghost_traces WHERE id <= (SELECT MAX(id) FROM ghost_traces) - ?1", [KEEP])?;
        Ok(())
    })
}

pub fn recent(db: &Db, limit: usize) -> Result<Vec<Trace>> {
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT id, ts, request, workflow, source, ms, ok, error, input_tokens, output_tokens, steps
             FROM ghost_traces ORDER BY ts DESC, id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit.clamp(1, 500) as i64], |r| {
            let steps: String = r.get(10)?;
            Ok(Trace {
                id: r.get(0)?, ts: r.get(1)?, request: r.get(2)?, workflow: r.get(3)?, source: r.get(4)?,
                ms: r.get::<_, i64>(5)? as u64, ok: r.get::<_, i64>(6)? != 0, error: r.get(7)?,
                input_tokens: r.get::<_, i64>(8)? as u64, output_tokens: r.get::<_, i64>(9)? as u64,
                steps: serde_json::from_str(&steps).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    })
}

/// Summary for the Traces page: totals, per-tool stats, and the newest runs.
pub fn summary_json(db: &Db, limit: usize) -> Value {
    let list = recent(db, 500).unwrap_or_default();
    let runs = list.len();
    let ok = list.iter().filter(|t| t.ok).count();
    let avg_ms = if runs == 0 {
        0
    } else {
        list.iter().map(|t| t.ms).sum::<u64>() / runs as u64
    };
    let tokens: u64 = list.iter().map(|t| t.input_tokens + t.output_tokens).sum();
    let mut tools: std::collections::BTreeMap<String, (u64, u64, u64)> = Default::default(); // calls, ok, total ms
    for s in list.iter().flat_map(|t| &t.steps) {
        let e = tools.entry(s.tool.clone()).or_default();
        e.0 += 1;
        e.1 += s.ok as u64;
        e.2 += s.ms;
    }
    let mut per_tool: Vec<Value> = tools.into_iter().map(|(tool, (calls, ok, ms))| json!({
        "tool": tool, "calls": calls, "ok_rate": ok as f64 / calls.max(1) as f64, "avg_ms": ms / calls.max(1),
    })).collect();
    per_tool.sort_by(|a, b| b["calls"].as_u64().cmp(&a["calls"].as_u64()));
    json!({
        "runs": runs, "ok_rate": if runs == 0 { 1.0 } else { ok as f64 / runs as f64 }, "avg_ms": avg_ms, "tokens": tokens,
        "tools": per_tool,
        "recent": list.into_iter().take(limit).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_and_summarise() {
        let db = Db::in_memory().unwrap();
        let step = |tool: &str, ms: u64, why: &str| ToolStep {
            tool: tool.into(),
            ok: why.is_empty(),
            ms,
            why: why.into(),
        };
        let t = |ok: bool, ms: u64, steps: Vec<ToolStep>| Trace {
            id: 0,
            ts: 1_000 + ms as i64,
            request: "x".into(),
            workflow: "quick".into(),
            source: "chat".into(),
            ms,
            ok,
            error: if ok { String::new() } else { "boom".into() },
            input_tokens: 10,
            output_tokens: 5,
            steps,
        };
        record(
            &db,
            &t(
                true,
                100,
                vec![
                    step("web_search", 40, ""),
                    step("fetch_url", 20, "404 Not Found"),
                ],
            ),
        )
        .unwrap();
        record(&db, &t(false, 300, vec![step("web_search", 60, "")])).unwrap();
        let s = summary_json(&db, 10);
        assert_eq!(s["runs"], 2);
        assert_eq!(s["ok_rate"], 0.5);
        assert_eq!(s["avg_ms"], 200);
        assert_eq!(s["tokens"], 30);
        assert_eq!(s["tools"][0]["tool"], "web_search");
        assert_eq!(s["tools"][0]["calls"], 2);
        assert_eq!(s["tools"][0]["avg_ms"], 50);
        assert_eq!(s["recent"][0]["ms"], 300, "newest first");
        assert_eq!(s["recent"][1]["steps"][1]["why"], "404 Not Found");
        let trail = [super::super::patterns::Step {
            tool: "open".into(),
            hint: String::new(),
            ok: false,
            ms: 1,
            why: "no such file".into(),
        }];
        assert_eq!(
            (
                steps(&trail, false)[0].why.as_str(),
                steps(&trail, true)[0].why.as_str()
            ),
            ("no such file", "")
        );
    }
}
