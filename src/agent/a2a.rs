//! Agent2Agent (A2A) protocol, JSON-RPC binding.
//!
//! Server: Ghost's agent card plus `message/send`, `tasks/get` and
//! `tasks/cancel`. Each incoming message becomes an inbound event (guarded,
//! routed, run in the background); the A2A task id is the inbound event id.
//! Client: `call_peer` sends work to an outside agent the user configured and
//! polls it until it finishes. Only configured peers can be called, and the
//! hop count travels along so agent chains stop at the guard's limit.

use anyhow::{bail, Context, Result};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

use super::db::Db;
use super::inbound::{self, Config, Event};
use super::{tasks, vault};

pub const PROTOCOL_VERSION: &str = "0.3.0";

type RpcResult = std::result::Result<Value, (i64, String)>;

pub fn agent_card(cfg: &Config, base: &str) -> Value {
    let a = &cfg.a2a;
    let base = base.trim_end_matches('/');
    let mut card = json!({
        "protocolVersion": PROTOCOL_VERSION,
        "name": a.name,
        "description": a.description,
        "url": format!("{base}/a2a"),
        "preferredTransport": "JSONRPC",
        "version": env!("CARGO_PKG_VERSION"),
        "provider": { "organization": "Ghost", "url": base },
        "capabilities": {
            "streaming": false,
            "pushNotifications": false,
            "stateTransitionHistory": false
        },
        "defaultInputModes": ["text/plain", "application/json"],
        "defaultOutputModes": ["text/plain"],
        "skills": [
            {
                "id": "assistant",
                "name": "Windows assistant",
                "description": "Works on its owner's Windows PC: files, documents, browser and desktop apps, within the authority its owner granted.",
                "tags": ["windows", "files", "browser", "automation"],
                "examples": ["Summarise the newest PDF in Downloads", "Check whether the nightly build log has errors"]
            },
            {
                "id": "research",
                "name": "Research",
                "description": "Searches the web and its owner's notes and answers with sources.",
                "tags": ["research", "web", "summaries"],
                "examples": ["What changed in the latest Rust release?"]
            }
        ]
    });
    if a.require_token {
        card["securitySchemes"] = json!({ "bearer": { "type": "http", "scheme": "bearer" } });
        card["security"] = json!([{ "bearer": [] }]);
    }
    card
}

fn rpc_ok(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn rpc_err(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Answer one JSON-RPC request body.
pub fn handle_rpc(
    dir: &Path,
    db: &Db,
    caller: &str,
    hops: u32,
    origin: &str,
    body: &[u8],
) -> Value {
    let req: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return rpc_err(&Value::Null, -32700, "Parse error"),
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    if req["jsonrpc"].as_str() != Some("2.0") || !req["method"].is_string() {
        return rpc_err(&id, -32600, "Invalid Request");
    }
    let p = &req["params"];
    let out = match req["method"].as_str().unwrap_or("") {
        "message/send" => message_send(dir, db, caller, hops, origin, p),
        "tasks/get" => task_get(db, p),
        "tasks/cancel" => task_cancel(db, p),
        "message/stream" | "tasks/resubscribe" => {
            Err((-32004, "This agent does not support streaming".to_owned()))
        }
        m if m.starts_with("tasks/pushNotificationConfig/") => {
            Err((-32003, "Push notifications are not supported".to_owned()))
        }
        _ => Err((-32601, "Method not found".to_owned())),
    };
    match out {
        Ok(v) => rpc_ok(&id, v),
        Err((code, msg)) => rpc_err(&id, code, &msg),
    }
}

fn parts_text(parts: &Value) -> String {
    parts
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|pt| {
            let kind = pt["kind"]
                .as_str()
                .or_else(|| pt["type"].as_str())
                .unwrap_or("");
            match kind {
                "text" => pt["text"].as_str().map(str::to_owned),
                "data" => serde_json::to_string_pretty(&pt["data"]).ok(),
                "file" => {
                    let name = pt["file"]["name"].as_str().unwrap_or("file");
                    Some(format!("[attached file \"{name}\" was not downloaded]"))
                }
                _ => None,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn message_send(
    dir: &Path,
    db: &Db,
    caller: &str,
    hops: u32,
    origin: &str,
    p: &Value,
) -> RpcResult {
    let msg = &p["message"];
    let text = parts_text(&msg["parts"]);
    if text.trim().is_empty() {
        return Err((
            -32602,
            "the message needs at least one text or data part".into(),
        ));
    }
    let meta = &msg["metadata"];
    let hops = hops.max(
        meta["ghost_hops"]
            .as_u64()
            .unwrap_or(0)
            .min(u32::MAX as u64) as u32,
    );
    let origin = if origin.is_empty() {
        meta["ghost_instance"].as_str().unwrap_or("")
    } else {
        origin
    };
    let context_id = msg["contextId"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let ev = Event {
        source: "a2a".into(),
        source_id: caller.to_owned(),
        sender: caller.to_owned(),
        subject: String::new(),
        text,
        hops,
        origin: origin.to_owned(),
        context_id,
        callback: String::new(),
    };
    let outcome = inbound::accept(db, dir, ev).map_err(|e| (-32603i64, format!("{e:#}")))?;
    task_json(db, outcome.event_id()).ok_or((-32603i64, "the task was not recorded".to_owned()))
}

struct Row {
    context_id: String,
    ev_status: String,
    detail: String,
    updated: i64,
    task_id: Option<String>,
    task_status: Option<String>,
    result: Option<String>,
    error: Option<String>,
}

fn row(db: &Db, event_id: &str) -> Option<Row> {
    db.with(|c| {
        Ok(c.query_row(
            "SELECT e.context_id, e.status, e.detail, COALESCE(t.updated_at, e.ts), e.task_id, \
             t.status, t.result, t.error FROM inbound_events e LEFT JOIN tasks t ON t.id = e.task_id \
             WHERE e.id = ?1 AND e.source = 'a2a'",
            [event_id],
            |r| {
                Ok(Row {
                    context_id: r.get(0)?,
                    ev_status: r.get(1)?,
                    detail: r.get(2)?,
                    updated: r.get(3)?,
                    task_id: r.get(4)?,
                    task_status: r.get(5)?,
                    result: r.get(6)?,
                    error: r.get(7)?,
                })
            },
        )
        .optional()?)
    })
    .ok()
    .flatten()
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.to_rfc3339())
        .unwrap_or_default()
}

fn agent_message(text: &str, context_id: &str, task_id: &str) -> Value {
    json!({
        "kind": "message",
        "role": "agent",
        "messageId": uuid::Uuid::new_v4().to_string(),
        "parts": [{ "kind": "text", "text": text }],
        "contextId": context_id,
        "taskId": task_id,
    })
}

fn task_json(db: &Db, event_id: &str) -> Option<Value> {
    let r = row(db, event_id)?;
    let state = match (r.ev_status.as_str(), r.task_status.as_deref()) {
        ("blocked" | "dropped", _) => "rejected",
        (_, Some("queued")) => "submitted",
        (_, Some("running")) => "working",
        (_, Some("completed")) => "completed",
        (_, Some("cancelled")) => "canceled",
        (_, Some("failed" | "interrupted" | "blocked")) => "failed",
        _ => "unknown",
    };
    let context_id = if r.context_id.is_empty() {
        event_id.to_owned()
    } else {
        r.context_id.clone()
    };
    let mut task = json!({
        "kind": "task",
        "id": event_id,
        "contextId": context_id,
        "status": { "state": state, "timestamp": iso(r.updated) },
    });
    let note = match state {
        "rejected" => Some(r.detail.clone()),
        "failed" => r.error.clone().or_else(|| Some(r.detail.clone())),
        _ => None,
    };
    if let Some(n) = note.filter(|n| !n.trim().is_empty()) {
        task["status"]["message"] = agent_message(&n, &context_id, event_id);
    }
    if state == "completed" {
        if let Some(res) = &r.result {
            task["artifacts"] = json!([{
                "artifactId": "result",
                "name": "result",
                "parts": [{ "kind": "text", "text": res }]
            }]);
        }
    }
    Some(task)
}

fn task_get(db: &Db, p: &Value) -> RpcResult {
    let id = p["id"]
        .as_str()
        .ok_or((-32602i64, "params.id is required".to_owned()))?;
    task_json(db, id).ok_or((-32001i64, "Task not found".to_owned()))
}

fn task_cancel(db: &Db, p: &Value) -> RpcResult {
    let id = p["id"]
        .as_str()
        .ok_or((-32602i64, "params.id is required".to_owned()))?;
    let r = row(db, id).ok_or((-32001i64, "Task not found".to_owned()))?;
    let cancelable = matches!(r.task_status.as_deref(), Some("queued" | "running"));
    let Some(task_id) = r.task_id.filter(|_| cancelable) else {
        return Err((-32002, "Task cannot be canceled".to_owned()));
    };
    tasks::cancel(db, &task_id).map_err(|e| (-32603i64, format!("{e:#}")))?;
    task_json(db, id).ok_or((-32001i64, "Task not found".to_owned()))
}

// ── Client ───────────────────────────────────────────────────────────────────

fn parts_join(parts: &Value) -> String {
    parts
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            p["text"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| p.get("data").map(|d| d.to_string()))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn message_text(m: &Value) -> String {
    parts_join(&m["parts"])
}

fn task_text(t: &Value) -> String {
    let out = t["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| parts_join(&a["parts"]))
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if out.is_empty() {
        message_text(&t["status"]["message"])
    } else {
        out
    }
}

struct PeerConn {
    name: String,
    endpoint: String,
    token: Option<String>,
    hops: u32,
    client: reqwest::Client,
}

async fn connect(dir: &Path, peer: &str, hops: u32) -> Result<PeerConn> {
    let cfg = Config::current(dir);
    let p = cfg
        .peers
        .iter()
        .find(|x| x.enabled && x.name.eq_ignore_ascii_case(peer.trim()))
        .with_context(|| {
            format!(
                "no enabled A2A peer named {peer:?}; the user adds peers on Ghost's Triggers page"
            )
        })?
        .clone();
    let next = hops + 1;
    if cfg.guard.max_hops > 0 && next >= cfg.guard.max_hops {
        bail!(
            "not calling {}: the agent chain would reach {next} hops (limit {})",
            p.name,
            cfg.guard.max_hops
        );
    }
    let token = vault::get(dir, &inbound::peer_secret_name(&p.name))
        .ok()
        .flatten();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;
    let endpoint = resolve_endpoint(&client, &p.url, token.as_deref()).await?;
    Ok(PeerConn {
        name: p.name,
        endpoint,
        token,
        hops: next,
        client,
    })
}

/// Find the JSON-RPC endpoint from the peer's agent card (same host only).
async fn resolve_endpoint(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
) -> Result<String> {
    let base = reqwest::Url::parse(url.trim()).context("the peer URL is not valid")?;
    let candidates: Vec<reqwest::Url> = if base.path().ends_with(".json") {
        vec![base.clone()]
    } else {
        let root = base.join("/")?;
        vec![
            root.join(".well-known/agent-card.json")?,
            root.join(".well-known/agent.json")?,
        ]
    };
    for c in candidates {
        let mut req = client.get(c);
        if let Some(t) = token {
            req = req.bearer_auth(t);
        }
        let Ok(resp) = req.send().await else { continue };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(card) = resp.json::<Value>().await else {
            continue;
        };
        if let Some(u) = card["url"].as_str() {
            let cu = reqwest::Url::parse(u).context("the agent card has a bad url")?;
            if cu.host_str() != base.host_str() {
                bail!(
                    "the agent card points to another host ({}); not following it",
                    cu.host_str().unwrap_or("?")
                );
            }
            return Ok(cu.to_string());
        }
    }
    if base.path().ends_with(".json") {
        bail!("could not read the agent card at {base}");
    }
    Ok(base.to_string())
}

async fn rpc(conn: &PeerConn, method: &str, params: Value) -> Result<Value> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": uuid::Uuid::new_v4().to_string(),
        "method": method,
        "params": params,
    });
    let mut req = conn
        .client
        .post(&conn.endpoint)
        .header("X-Ghost-Instance", inbound::instance_id())
        .header("X-Ghost-Hops", conn.hops.to_string())
        .json(&body);
    if let Some(t) = &conn.token {
        req = req.bearer_auth(t);
    }
    let resp = req.send().await?;
    let status = resp.status().as_u16();
    let v: Value = resp
        .json()
        .await
        .with_context(|| format!("{} answered HTTP {status} without JSON", conn.name))?;
    if let Some(e) = v.get("error") {
        bail!(
            "{} returned error {}: {}",
            conn.name,
            e["code"],
            e["message"].as_str().unwrap_or("")
        );
    }
    v.get("result")
        .cloned()
        .with_context(|| format!("{} answered without a result", conn.name))
}

fn describe(name: &str, task: &Value) -> Option<Result<String>> {
    let state = task["status"]["state"].as_str().unwrap_or("unknown");
    match state {
        "completed" => Some(Ok(task_text(task))),
        "failed" | "rejected" | "canceled" => Some(Err(anyhow::anyhow!(
            "{name} {state} the task: {}",
            message_text(&task["status"]["message"])
        ))),
        "input-required" | "auth-required" => Some(Ok(format!(
            "{name} needs more from you ({state}): {}",
            message_text(&task["status"]["message"])
        ))),
        _ => None,
    }
}

/// Send `text` to a configured peer and wait up to `wait_secs` for the answer.
pub async fn call_peer(
    dir: &Path,
    peer: &str,
    text: &str,
    hops: u32,
    wait_secs: u64,
) -> Result<String> {
    let conn = connect(dir, peer, hops).await?;
    let first = rpc(
        &conn,
        "message/send",
        json!({
            "message": {
                "kind": "message",
                "role": "user",
                "messageId": uuid::Uuid::new_v4().to_string(),
                "parts": [{ "kind": "text", "text": text }],
                "metadata": { "ghost_hops": conn.hops, "ghost_instance": inbound::instance_id() }
            },
            "configuration": { "blocking": false, "acceptedOutputModes": ["text/plain"] }
        }),
    )
    .await?;
    if first["kind"].as_str() == Some("message") {
        return Ok(message_text(&first));
    }
    let task_id = first["id"]
        .as_str()
        .with_context(|| format!("{} answered without a task id", conn.name))?
        .to_owned();
    let deadline = Instant::now() + Duration::from_secs(wait_secs.clamp(5, 600));
    let mut task = first;
    loop {
        if let Some(done) = describe(&conn.name, &task) {
            return done;
        }
        if Instant::now() >= deadline {
            return Ok(format!(
                "{} is still working (task {task_id}, state {}). Check later with a2a_call peer={} task_id={task_id}.",
                conn.name,
                task["status"]["state"].as_str().unwrap_or("unknown"),
                conn.name
            ));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        task = rpc(&conn, "tasks/get", json!({ "id": task_id })).await?;
    }
}

/// Look at a task sent to a peer earlier.
pub async fn check_task(dir: &Path, peer: &str, task_id: &str, hops: u32) -> Result<String> {
    let conn = connect(dir, peer, hops).await?;
    let task = rpc(&conn, "tasks/get", json!({ "id": task_id.trim() })).await?;
    match describe(&conn.name, &task) {
        Some(r) => r,
        None => Ok(format!(
            "{} is still working on task {} (state {}).",
            conn.name,
            task_id.trim(),
            task["status"]["state"].as_str().unwrap_or("unknown")
        )),
    }
}

pub fn peers_text(dir: &Path) -> String {
    let cfg = Config::current(dir);
    let list: Vec<String> = cfg
        .peers
        .iter()
        .filter(|p| p.enabled)
        .map(|p| {
            if p.description.trim().is_empty() {
                format!("- {} ({})", p.name, p.url)
            } else {
                format!("- {} ({}): {}", p.name, p.url, p.description.trim())
            }
        })
        .collect();
    if list.is_empty() {
        "No A2A peers are set up. The user can add outside agents on Ghost's Triggers page.".into()
    } else {
        format!("A2A peers you can call with a2a_call:\n{}", list.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_errors_and_send_flow() {
        let db = Db::in_memory().unwrap();
        let dir = std::env::temp_dir().join(format!("ghost-a2a-{}", uuid::Uuid::new_v4()));
        let bad = handle_rpc(&dir, &db, "t", 0, "", b"{not json");
        assert_eq!(bad["error"]["code"], -32700);
        let unknown = handle_rpc(
            &dir,
            &db,
            "t",
            0,
            "",
            br#"{"jsonrpc":"2.0","id":1,"method":"nope"}"#,
        );
        assert_eq!(unknown["error"]["code"], -32601);
        let send = handle_rpc(
            &dir,
            &db,
            &format!("caller-{}", uuid::Uuid::new_v4()),
            0,
            "",
            br#"{"jsonrpc":"2.0","id":2,"method":"message/send","params":{"message":{"role":"user","messageId":"m1","parts":[{"kind":"text","text":"hello"}]}}}"#,
        );
        assert_eq!(send["result"]["kind"], "task");
        assert_eq!(send["result"]["status"]["state"], "submitted");
        let id = send["result"]["id"].as_str().unwrap().to_owned();
        let got = handle_rpc(
            &dir,
            &db,
            "t",
            0,
            "",
            json!({"jsonrpc":"2.0","id":3,"method":"tasks/get","params":{"id": id}})
                .to_string()
                .as_bytes(),
        );
        assert_eq!(got["result"]["id"], id);
        let cancel = handle_rpc(
            &dir,
            &db,
            "t",
            0,
            "",
            json!({"jsonrpc":"2.0","id":4,"method":"tasks/cancel","params":{"id": id}})
                .to_string()
                .as_bytes(),
        );
        assert_eq!(cancel["result"]["status"]["state"], "canceled");
    }
}
