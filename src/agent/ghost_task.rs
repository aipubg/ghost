//! ghost_task.rs — ghost_task function registry DNA natively integrated into Ghost.
//!
//! Ghost's genetic self-building core. What lives here:
//!   - Versioned function registry: every function carries code, metadata,
//!     typed I/O params, dep graph, and an event-trigger list.
//!   - Topological DAG resolver: executes dependency subgraphs in order,
//!     detects cycles before they fire.
//!   - Event-driven trigger cascade: function completion automatically fires
//!     downstream subscribers with a full parent↔child log chain.
//!   - ReAct Thought→Action→Observation loop: multi-step reasoning with tool
//!     schemas exported as Anthropic-compatible JSON.
//!   - Self-building: Ghost decomposes a goal → synthesizes functions →
//!     registers them in its own function registry DB, extending itself at runtime.
//!   - Deterministic cosine-similarity embedding for semantic function lookup.
//!   - Safe user-managed dynamic tables via parameterised SQL.
//!   - Native handler registry: Ghost's built-in function pack (execute_wrapper,
//!     add_function, embed_input, find_similar, chat, choose_or_create,
//!     user_db_manage, plugin_runner, gpt_call, description_writer).

use anyhow::{bail, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use super::db::Db;
use super::text::unix_ms;
use once_cell::sync::Lazy;

// ── 1. Handler registry ──────────────────────────────────────────────────────

/// A native handler: (params, ctx, db) → Result<Value, String>
pub type NativeHandler =
    Arc<dyn Fn(Value, &ExecCtx, &Db) -> std::result::Result<Value, String> + Send + Sync>;

static HANDLERS: Lazy<RwLock<HashMap<String, NativeHandler>>> =
    Lazy::new(|| RwLock::new(HashMap::new()));

pub fn register_native<F>(name: &str, handler: F)
where
    F: Fn(Value, &ExecCtx, &Db) -> std::result::Result<Value, String> + Send + Sync + 'static,
{
    HANDLERS
        .write()
        .unwrap()
        .insert(name.to_string(), Arc::new(handler));
}

fn get_native(name: &str) -> Option<NativeHandler> {
    HANDLERS.read().unwrap().get(name).cloned()
}

// ── 2. Data models ───────────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ParamDef {
    pub name: String,
    pub param_type: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub required: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FuncVersion {
    pub id: i64,
    pub function_id: i64,
    pub name: String,
    pub version: i32,
    pub code: String,
    pub metadata: Value,
    pub is_active: bool,
    pub created_at: i64,
    pub input_params: Vec<ParamDef>,
    pub output_params: Vec<ParamDef>,
    pub dependencies: Vec<String>,
    pub triggers: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExecLog {
    pub id: i64,
    pub function_name: String,
    pub message: String,
    pub created_at: i64,
    pub params: Value,
    pub output: Value,
    pub time_ms: f64,
    pub log_type: String,
    pub parent_log_id: Option<i64>,
    pub triggered_by: Option<i64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TriggerRec {
    pub id: i64,
    pub triggered_function: String,
    pub triggering_function: Option<String>,
}

pub struct ExecCtx {
    pub log_id: i64,
}

// ── 3. DB tables ─────────────────────────────────────────────────────────────

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch("
            CREATE TABLE IF NOT EXISTS ghost_task_functions (
                id   INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE
            );
            CREATE TABLE IF NOT EXISTS ghost_task_function_versions (
                id             INTEGER PRIMARY KEY AUTOINCREMENT,
                function_id    INTEGER NOT NULL,
                name           TEXT NOT NULL,
                version        INTEGER NOT NULL DEFAULT 1,
                code           TEXT NOT NULL DEFAULT '',
                metadata       TEXT NOT NULL DEFAULT '{}',
                is_active      INTEGER NOT NULL DEFAULT 1,
                created_at     INTEGER NOT NULL,
                input_params   TEXT NOT NULL DEFAULT '[]',
                output_params  TEXT NOT NULL DEFAULT '[]',
                dependencies   TEXT NOT NULL DEFAULT '[]',
                triggers       TEXT NOT NULL DEFAULT '[]',
                FOREIGN KEY (function_id) REFERENCES ghost_task_functions(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS ghost_task_fv_name ON ghost_task_function_versions(name, is_active);
            CREATE TABLE IF NOT EXISTS ghost_task_logs (
                id                INTEGER PRIMARY KEY AUTOINCREMENT,
                function_name     TEXT NOT NULL,
                message           TEXT NOT NULL DEFAULT '',
                created_at        INTEGER NOT NULL,
                params            TEXT,
                output            TEXT,
                time_ms           REAL,
                log_type          TEXT NOT NULL DEFAULT 'started',
                parent_log_id     INTEGER,
                triggered_by      INTEGER,
                error             TEXT
            );
            CREATE INDEX IF NOT EXISTS ghost_task_logs_fn ON ghost_task_logs(function_name, id);
            CREATE TABLE IF NOT EXISTS ghost_task_triggers (
                id                   INTEGER PRIMARY KEY AUTOINCREMENT,
                triggered_function   TEXT NOT NULL,
                triggering_function  TEXT
            );
        ")?;
        Ok(())
    })?;
    load_builtin_packs();
    Ok(())
}

// ── 4. Function registry CRUD ────────────────────────────────────────────────

pub fn func_define(
    db: &Db,
    name: &str,
    code: &str,
    description: Option<&str>,
    input_params: Vec<ParamDef>,
    output_params: Vec<ParamDef>,
    dependencies: Vec<String>,
    triggers: Vec<String>,
    extra_meta: Option<Value>,
) -> Result<FuncVersion> {
    let now = unix_ms();
    let mut meta = extra_meta
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    if let Some(d) = description {
        meta.insert("description".into(), Value::String(d.into()));
    }
    let meta_val = Value::Object(meta);

    db.with(|c| {
        c.execute("INSERT OR IGNORE INTO ghost_task_functions(name) VALUES(?1)", params![name])?;
        let fid: i64 = c.query_row("SELECT id FROM ghost_task_functions WHERE name=?1", params![name], |r| r.get(0))?;
        let next_ver: i32 = c.query_row(
            "SELECT COALESCE(MAX(version),0)+1 FROM ghost_task_function_versions WHERE function_id=?1",
            params![fid], |r| r.get(0))?;
        c.execute("UPDATE ghost_task_function_versions SET is_active=0 WHERE function_id=?1", params![fid])?;
        c.execute(
            "INSERT INTO ghost_task_function_versions(function_id,name,version,code,metadata,is_active,created_at,input_params,output_params,dependencies,triggers)
             VALUES(?1,?2,?3,?4,?5,1,?6,?7,?8,?9,?10)",
            params![
                fid, name, next_ver, code, serde_json::to_string(&meta_val)?,
                now as i64, serde_json::to_string(&input_params)?,
                serde_json::to_string(&output_params)?, serde_json::to_string(&dependencies)?,
                serde_json::to_string(&triggers)?
            ],
        )?;
        let row_id = c.last_insert_rowid();
        // Register declared downstream triggers
        for t in &triggers {
            c.execute("INSERT INTO ghost_task_triggers(triggered_function, triggering_function) VALUES(?1,?2)",
                params![t, name])?;
        }
        Ok(FuncVersion {
            id: row_id, function_id: fid, name: name.into(), version: next_ver,
            code: code.into(), metadata: meta_val, is_active: true,
            created_at: now as i64, input_params, output_params, dependencies, triggers,
        })
    })
}

pub fn func_get(db: &Db, name: &str) -> Result<Option<FuncVersion>> {
    db.with(|c| {
        let mut s = c.prepare(
            "SELECT id,function_id,name,version,code,metadata,is_active,created_at,
                    input_params,output_params,dependencies,triggers
             FROM ghost_task_function_versions WHERE name=?1 AND is_active=1 LIMIT 1",
        )?;
        let mut rows = s.query(params![name])?;
        if let Some(r) = rows.next()? {
            Ok(Some(map_fv(r)?))
        } else {
            Ok(None)
        }
    })
}

pub fn func_list(db: &Db) -> Result<Vec<FuncVersion>> {
    db.with(|c| {
        let mut s = c.prepare(
            "SELECT id,function_id,name,version,code,metadata,is_active,created_at,
                    input_params,output_params,dependencies,triggers
             FROM ghost_task_function_versions WHERE is_active=1 ORDER BY name ASC",
        )?;
        let rows = s
            .query_map([], |r| Ok(map_fv(r)))?
            .filter_map(|r| r.ok())
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    })
}

pub fn func_versions(db: &Db, name: &str) -> Result<Vec<FuncVersion>> {
    db.with(|c| {
        let mut s = c.prepare(
            "SELECT id,function_id,name,version,code,metadata,is_active,created_at,
                    input_params,output_params,dependencies,triggers
             FROM ghost_task_function_versions WHERE name=?1 ORDER BY version DESC",
        )?;
        let rows = s
            .query_map(params![name], |r| Ok(map_fv(r)))?
            .filter_map(|r| r.ok())
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    })
}

pub fn func_activate(db: &Db, name: &str, version: i32) -> Result<bool> {
    db.with(|c| {
        c.execute(
            "UPDATE ghost_task_function_versions SET is_active=0 WHERE name=?1",
            params![name],
        )?;
        let n = c.execute(
            "UPDATE ghost_task_function_versions SET is_active=1 WHERE name=?1 AND version=?2",
            params![name, version],
        )?;
        Ok(n > 0)
    })
}

fn map_fv(r: &rusqlite::Row) -> Result<FuncVersion, rusqlite::Error> {
    let meta_s: String = r.get(5)?;
    let ip_s: String = r.get(8)?;
    let op_s: String = r.get(9)?;
    let dep_s: String = r.get(10)?;
    let trig_s: String = r.get(11)?;
    Ok(FuncVersion {
        id: r.get(0)?,
        function_id: r.get(1)?,
        name: r.get(2)?,
        version: r.get(3)?,
        code: r.get(4)?,
        metadata: serde_json::from_str(&meta_s).unwrap_or(Value::Null),
        is_active: r.get::<_, i32>(6)? == 1,
        created_at: r.get(7)?,
        input_params: serde_json::from_str(&ip_s).unwrap_or_default(),
        output_params: serde_json::from_str(&op_s).unwrap_or_default(),
        dependencies: serde_json::from_str(&dep_s).unwrap_or_default(),
        triggers: serde_json::from_str(&trig_s).unwrap_or_default(),
    })
}

// ── 5. Execution log CRUD ────────────────────────────────────────────────────

fn log_add(
    db: &Db,
    func: &str,
    msg: &str,
    params_v: &Value,
    log_type: &str,
    parent: Option<i64>,
    triggered_by: Option<i64>,
) -> Result<i64> {
    let now = unix_ms() as i64;
    db.with(|c| {
        c.execute(
            "INSERT INTO ghost_task_logs(function_name,message,created_at,params,output,time_ms,log_type,parent_log_id,triggered_by)
             VALUES(?1,?2,?3,?4,'null',0.0,?5,?6,?7)",
            params![func, msg, now, serde_json::to_string(params_v)?, log_type, parent, triggered_by])?;
        Ok(c.last_insert_rowid())
    })
}

fn log_update(
    db: &Db,
    log_id: i64,
    output: &Value,
    time_ms: f64,
    log_type: &str,
    msg: &str,
    error: Option<&str>,
) -> Result<()> {
    db.with(|c| {
        c.execute(
            "UPDATE ghost_task_logs SET output=?1,time_ms=?2,log_type=?3,message=?4,error=?5 WHERE id=?6",
            params![serde_json::to_string(output)?, time_ms, log_type, msg, error, log_id])?;
        Ok(())
    })
}

pub fn log_get(db: &Db, func: Option<&str>, limit: usize) -> Result<Vec<ExecLog>> {
    db.with(|c| {
        let rows: Vec<ExecLog> = match func {
            Some(n) => {
                let mut s = c.prepare("SELECT id,function_name,message,created_at,params,output,time_ms,log_type,parent_log_id,triggered_by,error FROM ghost_task_logs WHERE function_name=?1 ORDER BY id DESC LIMIT ?2")?;
                let x: Vec<ExecLog> = s.query_map(params![n, limit as i64], map_log)?.filter_map(|r| r.ok()).collect(); x
            }
            None => {
                let mut s = c.prepare("SELECT id,function_name,message,created_at,params,output,time_ms,log_type,parent_log_id,triggered_by,error FROM ghost_task_logs ORDER BY id DESC LIMIT ?1")?;
                let x: Vec<ExecLog> = s.query_map(params![limit as i64], map_log)?.filter_map(|r| r.ok()).collect(); x
            }
        };
        Ok(rows)
    })
}

pub fn log_bundle(db: &Db, log_id: i64) -> Result<Vec<ExecLog>> {
    db.with(|c| {
        let mut s = c.prepare(r#"
            WITH RECURSIVE bundle AS (
                SELECT id,function_name,message,created_at,params,output,time_ms,log_type,parent_log_id,triggered_by,error
                FROM ghost_task_logs WHERE id=?1
                UNION ALL
                SELECT l.id,l.function_name,l.message,l.created_at,l.params,l.output,l.time_ms,l.log_type,l.parent_log_id,l.triggered_by,l.error
                FROM ghost_task_logs l
                JOIN bundle b ON l.parent_log_id=b.id OR l.triggered_by=b.id
            )
            SELECT DISTINCT * FROM bundle ORDER BY id ASC
        "#)?;
        let rows = s.query_map(params![log_id], map_log)?.filter_map(|r| r.ok()).collect();
        Ok(rows)
    })
}

fn map_log(r: &rusqlite::Row) -> rusqlite::Result<ExecLog> {
    let p_s: Option<String> = r.get(4)?;
    let o_s: Option<String> = r.get(5)?;
    Ok(ExecLog {
        id: r.get(0)?,
        function_name: r.get(1)?,
        message: r.get(2)?,
        created_at: r.get(3)?,
        params: p_s
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null),
        output: o_s
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null),
        time_ms: r.get(6)?,
        log_type: r.get(7)?,
        parent_log_id: r.get(8)?,
        triggered_by: r.get(9)?,
        error: r.get(10)?,
    })
}

// ── 6. Trigger registry ──────────────────────────────────────────────────────

pub fn trigger_add(db: &Db, triggered: &str, triggering: Option<&str>) -> Result<()> {
    db.with(|c| {
        c.execute(
            "INSERT INTO ghost_task_triggers(triggered_function,triggering_function) VALUES(?1,?2)",
            params![triggered, triggering],
        )?;
        Ok(())
    })
}

fn triggers_for(db: &Db, func: &str) -> Vec<TriggerRec> {
    db.with(|c| {
        let mut s = c.prepare(
            "SELECT id,triggered_function,triggering_function FROM ghost_task_triggers WHERE triggering_function=?1"
        )?;
        let rows: Vec<TriggerRec> = s.query_map(params![func], |r| Ok(TriggerRec {
            id: r.get(0)?, triggered_function: r.get(1)?, triggering_function: r.get(2)?,
        }))?.filter_map(|r| r.ok()).collect();
        Ok(rows)
    }).unwrap_or_default()
}

// ── 7. DAG dependency resolver ───────────────────────────────────────────────

fn resolve_dag(db: &Db, root: &str) -> Result<Vec<String>> {
    let mut order = Vec::new();
    let mut visited = HashSet::new();
    let mut visiting = HashSet::new();
    dfs_resolve(db, root, root, &mut visiting, &mut visited, &mut order)?;
    Ok(order)
}

fn dfs_resolve(
    db: &Db,
    current: &str,
    parent: &str,
    visiting: &mut HashSet<String>,
    visited: &mut HashSet<String>,
    order: &mut Vec<String>,
) -> Result<()> {
    if visiting.contains(current) {
        bail!("dependency cycle detected involving '{}'", current);
    }
    if visited.contains(current) {
        return Ok(());
    }
    visiting.insert(current.to_string());
    if let Some(func) = func_get(db, current)? {
        for dep in &func.dependencies {
            dfs_resolve(db, dep, current, visiting, visited, order)?;
        }
    } else if current != parent {
        bail!("missing dependency '{}' required by '{}'", current, parent);
    }
    visiting.remove(current);
    visited.insert(current.to_string());
    order.push(current.to_string());
    Ok(())
}

// ── 8. Execution engine ──────────────────────────────────────────────────────

thread_local! {
    static EXECUTION_STACK: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn execute(
    db: &Db,
    function_name: &str,
    params_v: Value,
    parent_log_id: Option<i64>,
    triggered_by: Option<i64>,
) -> Result<Value> {
    EXECUTION_STACK.with(|stack| {
        let mut stack = stack.borrow_mut();
        if stack.len() >= 32 || stack.iter().any(|name| name == function_name) {
            bail!("Recursive function/trigger cycle or depth limit reached at '{function_name}'");
        }
        stack.push(function_name.to_owned());
        Ok(())
    })?;
    let _stack = scopeguard::guard((), |_| {
        EXECUTION_STACK.with(|s| {
            s.borrow_mut().pop();
        })
    });
    let func = func_get(db, function_name)?
        .ok_or_else(|| anyhow::anyhow!("function '{}' not found", function_name))?;

    let log_id = log_add(
        db,
        function_name,
        "started",
        &params_v,
        "started",
        parent_log_id,
        triggered_by,
    )?;
    let dag = resolve_dag(db, function_name);

    let ctx = ExecCtx { log_id };
    let start = Instant::now();

    let result = if let Err(e) = dag {
        Err(e)
    } else if let Some(handler) = get_native(function_name) {
        handler(params_v.clone(), &ctx, db).map_err(|e| anyhow::anyhow!(e))
    } else {
        Err(anyhow::anyhow!("Function '{}' v{} is stored but has no executable handler; no work was performed. Implement a custom tool or use an existing tool.", function_name, func.version))
    };

    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    match result {
        Ok(output) => {
            let _ = log_update(
                db,
                log_id,
                &output,
                elapsed_ms,
                "success",
                "completed",
                None,
            );
            dispatch_triggers(db, function_name, &output, log_id);
            Ok(output)
        }
        Err(e) => {
            let err_s = e.to_string();
            let _ = log_update(
                db,
                log_id,
                &Value::Null,
                elapsed_ms,
                "error",
                "failed",
                Some(&err_s),
            );
            Err(e)
        }
    }
}

fn dispatch_triggers(db: &Db, triggering: &str, output: &Value, log_id: i64) {
    for trig in triggers_for(db, triggering) {
        let tname = trig.triggered_function;
        if tname == triggering {
            continue;
        }
        let tp = json!({"action": "completed", "triggered_by": triggering, "output": output});
        if let Err(e) = execute(db, &tname, tp.clone(), Some(log_id), Some(log_id)) {
            let _ = log_add(
                db,
                &tname,
                &format!("Trigger failed: {e}"),
                &tp,
                "error",
                Some(log_id),
                Some(log_id),
            );
        }
    }
}

// ── 9. Deterministic embedding + cosine similarity ───────────────────────────

pub fn embed_text(text: &str) -> Vec<f32> {
    let mut v = vec![0.0f32; 32];
    let bytes = text.as_bytes();
    // 2-gram weighted accumulation for more discriminative embedding
    for (i, window) in bytes.windows(2).enumerate() {
        let mut h = Sha256::new();
        h.update(&[window[0], window[1], (i % 256) as u8]);
        let d = h.finalize();
        for (j, b) in d.iter().enumerate() {
            v[j % 32] += (*b as f32) / 255.0;
        }
    }
    for (i, b) in bytes.iter().enumerate() {
        v[i % 32] += (*b as f32) / 255.0;
    }
    let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in &mut v {
            *x /= norm;
        }
    }
    v
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

pub fn find_similar(db: &Db, query: &str, top_n: usize) -> Result<Vec<(String, f32, String)>> {
    let q_emb = embed_text(query);
    let funcs = func_list(db)?;
    let mut scores: Vec<(String, f32, String)> = funcs
        .iter()
        .map(|f| {
            let desc = f
                .metadata
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or(&f.name);
            let emb = embed_text(&format!("{} {}", f.name, desc));
            let s = cosine(&q_emb, &emb);
            (f.name.clone(), s, desc.to_string())
        })
        .collect();
    scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    scores.truncate(top_n);
    Ok(scores)
}

// ── 10. ReAct loop ───────────────────────────────────────────────────────────

// ── 11. Self-building agent ──────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SynthFunc {
    pub name: String,
    pub description: String,
    pub code: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SelfBuildReport {
    pub persona: String,
    pub generated_queries: Vec<String>,
    pub synthesized: Vec<SynthFunc>,
    pub total_added: usize,
}

pub fn self_build(db: &Db, persona: &str, count: usize) -> SelfBuildReport {
    let pl = persona.to_lowercase();
    let mut queries: Vec<String> =
        if pl.contains("security") || pl.contains("hacker") || pl.contains("pentest") {
            vec![
                "Enumerate subdomains and probe for live hosts.".into(),
                "Scan endpoints for secret keys in JS bundles.".into(),
                "Fuzz parameters for SQL injection and XSS.".into(),
                "Check OAuth flows for redirect_uri bypass and state reuse.".into(),
                "Identify SSRF attack surface from webhook/image params.".into(),
            ]
        } else if pl.contains("devops") || pl.contains("engineer") || pl.contains("sre") {
            vec![
                "Scan repository for unrotated API tokens and alert via Slack.".into(),
                "Automate staging cluster health checks and restart unhealthy pods.".into(),
                "Generate daily deployment velocity summary from GitHub releases.".into(),
            ]
        } else if pl.contains("sales") || pl.contains("marketing") {
            vec![
                "Extract recent lead emails from CRM and draft custom follow-up pitches.".into(),
                "Calculate conversion rates across outbound channels for Q3.".into(),
                "Enrich target company profiles with headcount and tech stack.".into(),
            ]
        } else {
            vec![
                format!(
                    "Fetch latest updates and compile a daily digest for {}.",
                    persona
                ),
                format!("Automate priority task reminders for {}.", persona),
                format!("Calculate weekly operational metrics for {}.", persona),
            ]
        };
    queries.truncate(count.max(1));

    let mut synthesized = Vec::new();
    for q in &queries {
        let slug: String = q
            .split_whitespace()
            .take(3)
            .flat_map(|w| w.chars().filter(|c| c.is_ascii_alphanumeric()))
            .collect::<String>()
            .to_lowercase();
        let func_name = format!("gen_{}", slug);
        let desc = format!(
            "Unimplemented draft requiring implementation and validation: {}",
            q
        );
        let code = format!(
            "// Ghost function draft: not implemented or validated\n// Goal: {}\npub fn {}() -> Result<String, String> {{\n    Err(\"Draft only: implement and validate before use\".to_string())\n}}",
            q, func_name
        );
        if let Ok(fv) = func_define(
            db,
            &func_name,
            &code,
            Some(&desc),
            vec![],
            vec![],
            vec![],
            vec![],
            None,
        ) {
            synthesized.push(SynthFunc {
                name: fv.name,
                description: desc,
                code,
            });
        }
    }

    SelfBuildReport {
        persona: persona.into(),
        generated_queries: queries,
        total_added: synthesized.len(),
        synthesized,
    }
}

// ── 12. User-managed dynamic tables ─────────────────────────────────────────

pub fn user_table_create(db: &Db, table: &str, columns: &[(&str, &str)]) -> Result<()> {
    validate_ident(table)?;
    let mut col_defs = vec!["id INTEGER PRIMARY KEY AUTOINCREMENT".to_string()];
    for (name, typ) in columns {
        validate_ident(name)?;
        let t = match typ.to_uppercase().as_str() {
            "INT" | "INTEGER" => "INTEGER",
            "FLOAT" | "REAL" | "DOUBLE" => "REAL",
            "BLOB" => "BLOB",
            _ => "TEXT",
        };
        col_defs.push(format!("{} {}", name, t));
    }
    let sql = format!(
        "CREATE TABLE IF NOT EXISTS {} ({})",
        table,
        col_defs.join(", ")
    );
    db.with(|c| {
        c.execute(&sql, [])?;
        Ok(())
    })
}

pub fn user_table_list(db: &Db) -> Result<Vec<String>> {
    db.with(|c| {
        let mut s = c.prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'
             AND name NOT IN ('ghost_task_functions','ghost_task_function_versions','ghost_task_logs','ghost_task_triggers')"
        )?;
        let rows = s.query_map([], |r| r.get(0))?.filter_map(|r| r.ok()).collect();
        Ok(rows)
    })
}

pub fn user_table_insert(
    db: &Db,
    table: &str,
    data: &serde_json::Map<String, Value>,
) -> Result<i64> {
    validate_ident(table)?;
    let mut cols = Vec::new();
    let mut vals: Vec<String> = Vec::new();
    for (k, v) in data {
        if k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            cols.push(k.clone());
            vals.push(match v {
                Value::String(s) => s.clone(),
                Value::Null => "".into(),
                other => other.to_string(),
            });
        }
    }
    if cols.is_empty() {
        bail!("no valid columns");
    }
    let placeholders = cols
        .iter()
        .enumerate()
        .map(|(i, _)| format!("?{}", i + 1))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "INSERT INTO {} ({}) VALUES ({})",
        table,
        cols.join(","),
        placeholders
    );
    db.with(|c| {
        let p: Vec<&dyn rusqlite::ToSql> = vals.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
        c.execute(&sql, p.as_slice())?;
        Ok(c.last_insert_rowid())
    })
}

pub fn user_table_query(db: &Db, table: &str) -> Result<Vec<Value>> {
    validate_ident(table)?;
    db.with(|c| {
        let mut s = c.prepare(&format!("SELECT * FROM {}", table))?;
        let cols: Vec<String> = s.column_names().iter().map(|n| n.to_string()).collect();
        let rows = s
            .query_map([], |row| {
                let mut map = serde_json::Map::new();
                for (i, name) in cols.iter().enumerate() {
                    let v = if let Ok(x) = row.get::<_, i64>(i) {
                        json!(x)
                    } else if let Ok(x) = row.get::<_, f64>(i) {
                        json!(x)
                    } else if let Ok(x) = row.get::<_, String>(i) {
                        json!(x)
                    } else {
                        Value::Null
                    };
                    map.insert(name.clone(), v);
                }
                Ok(Value::Object(map))
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    })
}

fn validate_ident(name: &str) -> Result<()> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("invalid identifier '{}'", name);
    }
    Ok(())
}

// ── 13. Formatting helpers ───────────────────────────────────────────────────

pub fn format_func(f: &FuncVersion) -> String {
    let desc = f
        .metadata
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("—");
    format!(
        "**{}** v{}{}\n  {}\n  deps: [{}]  triggers: [{}]",
        f.name,
        f.version,
        if f.is_active { " ✓" } else { " (inactive)" },
        desc,
        f.dependencies.join(", "),
        f.triggers.join(", ")
    )
}

pub fn format_log(l: &ExecLog) -> String {
    let err_part = l
        .error
        .as_deref()
        .map(|e| format!("  error: {}", e))
        .unwrap_or_default();
    format!(
        "[{}] **{}** {} ({:.1}ms){}",
        l.id, l.function_name, l.log_type, l.time_ms, err_part
    )
}

// ── 14. Built-in function packs ──────────────────────────────────────────────

fn load_builtin_packs() {
    // execute_function_wrapper
    register_native("execute_function_wrapper", |params, _ctx, db| {
        let name = params["function_name"]
            .as_str()
            .ok_or("missing function_name")?;
        let inner = params.get("params").cloned().unwrap_or(json!({}));
        execute(db, name, inner, Some(_ctx.log_id), None).map_err(|e| e.to_string())
    });

    // add_new_function
    register_native("add_new_function", |params, _ctx, db| {
        let name = params["name"].as_str().ok_or("missing name")?;
        let code = params["code"].as_str().unwrap_or("");
        let desc = params["description"].as_str();
        func_define(db, name, code, desc, vec![], vec![], vec![], vec![], None)
            .map(|f| json!({"success": true, "name": f.name, "version": f.version}))
            .map_err(|e| e.to_string())
    });

    // get_all_functions_wrapper
    register_native("get_all_functions_wrapper", |_p, _ctx, db| {
        func_list(db)
            .map(|fs| serde_json::to_value(fs).unwrap_or(json!([])))
            .map_err(|e| e.to_string())
    });

    // get_function_wrapper
    register_native("get_function_wrapper", |params, _ctx, db| {
        let name = params["name"].as_str().unwrap_or("");
        func_get(db, name)
            .map(|f| serde_json::to_value(f).unwrap_or(Value::Null))
            .map_err(|e| e.to_string())
    });

    // embed_input
    register_native("embed_input", |params, _ctx, _db| {
        let text = params["input_text"].as_str().unwrap_or("");
        let emb = embed_text(text);
        Ok(json!({"embedding": emb, "dimensions": 32}))
    });

    // find_similar_function
    register_native("find_similar_function", |params, _ctx, db| {
        let desc = params["description"].as_str().unwrap_or("");
        let top_n = params["top_n"].as_u64().unwrap_or(3) as usize;
        find_similar(db, desc, top_n)
            .map(|r| {
                json!(r
                    .into_iter()
                    .map(|(n, s, d)| json!({"name":n,"score":s,"description":d}))
                    .collect::<Vec<_>>())
            })
            .map_err(|e| e.to_string())
    });

    // choose_or_create_function
    register_native("choose_or_create_function", |params, ctx, db| {
        let input = params["user_input"].as_str().unwrap_or("");
        let sim = execute(
            db,
            "find_similar_function",
            json!({"description": input, "top_n": 1}),
            Some(ctx.log_id),
            None,
        )
        .map_err(|e| e.to_string())?;
        if let Some(top) = sim.as_array().and_then(|a| a.first()) {
            let score = top["score"].as_f64().unwrap_or(0.0);
            if score > 0.8 {
                let fn_name = top["name"].as_str().unwrap_or("");
                return Ok(
                    json!({"action": "use_existing", "function_name": fn_name, "confidence": score}),
                );
            }
        }
        let clean: String = input
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(12)
            .collect::<String>()
            .to_lowercase();
        let name = format!("gen_{}", clean);
        let code = format!("// Auto-synthesized for: {}", input);
        func_define(
            db,
            &name,
            &code,
            Some(input),
            vec![],
            vec![],
            vec![],
            vec![],
            None,
        )
        .map(|f| json!({"action": "created", "function_name": f.name, "version": f.version}))
        .map_err(|e| e.to_string())
    });

    // gpt_call
    register_native("gpt_call", |_params, _ctx, _db| {
        Err("This legacy function has no model client. Use the agent runtime or spawn_agents for a real model request.".into())
    });

    // description_writer
    register_native("description_writer", |params, ctx, db| {
        let code = params["function_code"].as_str().unwrap_or("");
        let gpt_res = execute(
            db,
            "gpt_call",
            json!({"prompt": format!("Describe: {}", code)}),
            Some(ctx.log_id),
            None,
        )
        .map_err(|e| e.to_string())?;
        Ok(
            json!({"description": format!("Auto-generated description ({} chars)", code.len()), "raw": gpt_res}),
        )
    });

    // user_db_manage
    register_native("user_db_manage", |params, _ctx, db| {
        let action = params["action"].as_str().unwrap_or("list_tables");
        match action {
            "list_tables" => user_table_list(db)
                .map(|t| json!({"tables": t}))
                .map_err(|e| e.to_string()),
            "create_table" => {
                let table = params["table"].as_str().ok_or("missing table")?;
                user_table_create(db, table, &[("title", "TEXT"), ("content", "TEXT")])
                    .map_err(|e| e.to_string())?;
                Ok(json!({"success": true, "table": table}))
            }
            "insert" => {
                let table = params["table"].as_str().ok_or("missing table")?;
                let data = params["data"].as_object().ok_or("missing data")?;
                let id = user_table_insert(db, table, data).map_err(|e| e.to_string())?;
                Ok(json!({"success": true, "inserted_id": id}))
            }
            "query" => {
                let table = params["table"].as_str().ok_or("missing table")?;
                user_table_query(db, table)
                    .map(|r| json!({"records": r}))
                    .map_err(|e| e.to_string())
            }
            other => Err(format!("unknown action '{}'", other)),
        }
    });

    // plugin_runner
    register_native("plugin_runner", |params, _ctx, _db| {
        let plugin = params["plugin"].as_str().unwrap_or("");
        match plugin {
            "serpapi" | "firecrawl" | "e2b" | "airtable" => Err(format!("Plugin '{plugin}' has no connected adapter; no external request was made. Configure an MCP/custom tool adapter, or use web_search/fetch_url/run_python for supported local alternatives.")),
            other => Err(format!("unknown plugin '{}'", other)),
        }
    });
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    #[test]
    fn trigger_cycles_terminate_and_leave_stack_reusable() {
        let db = Db::in_memory().unwrap();
        ensure_tables(&db).unwrap();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for name in ["audit_cycle_a", "audit_cycle_b"] {
            func_define(&db, name, "", None, vec![], vec![], vec![], vec![], None).unwrap();
            let calls = calls.clone();
            register_native(name, move |_, _, _| {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(json!({"done":true}))
            });
        }
        trigger_add(&db, "audit_cycle_b", Some("audit_cycle_a")).unwrap();
        trigger_add(&db, "audit_cycle_a", Some("audit_cycle_b")).unwrap();
        execute(&db, "audit_cycle_a", json!({}), None, None).unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(log_get(&db, None, 20)
            .unwrap()
            .iter()
            .any(|l| l.log_type == "error" && l.message.contains("cycle")));
        execute(&db, "audit_cycle_a", json!({}), None, None).unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 4);
    }
    #[test]
    fn unimplemented_functions_and_plugins_never_report_success() {
        let db = Db::in_memory().unwrap();
        ensure_tables(&db).unwrap();
        let report = self_build(&db, "audit reliability", 1);
        assert_eq!(report.total_added, 1);
        let name = &report.synthesized[0].name;
        assert!(execute(&db, name, json!({}), None, None).is_err());
        assert_eq!(log_get(&db, Some(name), 10).unwrap()[0].log_type, "error");
        let ctx = ExecCtx { log_id: 0 };
        assert!(get_native("gpt_call").unwrap()(json!({"prompt":"test"}), &ctx, &db).is_err());
        for plugin in ["serpapi", "firecrawl", "e2b", "airtable"] {
            assert!(
                get_native("plugin_runner").unwrap()(json!({"plugin":plugin}), &ctx, &db).is_err()
            );
        }
    }
}
