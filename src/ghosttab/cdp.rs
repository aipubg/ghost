//! One persistent Chrome DevTools Protocol connection (GhostTab `cdp.rs`, made
//! concurrent). A reader task routes replies to their callers by id and keeps
//! per-tab console logs; JavaScript dialogs are accepted automatically so a page
//! can never stall the agent.

use anyhow::{bail, Context, Result};
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::{connect_async, tungstenite::Message};

const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const LOG_LIMIT: usize = 300;

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

#[derive(Default)]
pub struct Logs {
    /// sessionId → recent console lines, errors and dialogs.
    pub by_session: HashMap<String, VecDeque<String>>,
    /// Sessions Chrome reported as detached (closed tab, crash).
    pub detached: VecDeque<String>,
    /// Newly created page targets `(opener_target_id, new_target_id)` observed via `Target.targetCreated`.
    pub created: Vec<(Option<String>, String)>,
}

pub struct Conn {
    out: mpsc::UnboundedSender<String>,
    pending: Pending,
    next: Arc<AtomicU64>,
    closed: Arc<AtomicBool>,
    pub logs: Arc<Mutex<Logs>>,
}

#[derive(Clone, Default)]
pub struct StealthOpts {
    pub enabled: bool,
    pub headless: bool,
    pub user_agent: Option<String>,
}

impl Conn {

    pub async fn connect_with_stealth(ws_url: &str, stealth: StealthOpts) -> Result<Arc<Self>> {
        let (socket, _) = tokio::time::timeout(Duration::from_secs(10), connect_async(ws_url))
            .await
            .context("timed out connecting to the browser")?
            .context("could not connect to the browser's DevTools socket")?;
        let (mut sink, mut stream) = socket.split();
        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
        let pending: Pending = Arc::default();
        let next = Arc::new(AtomicU64::new(1));
        let closed = Arc::new(AtomicBool::new(false));
        let logs: Arc<Mutex<Logs>> = Arc::default();

        tokio::spawn(async move {
            while let Some(text) = out_rx.recv().await {
                if sink.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
        });

        let (p, c, l, o, n) = (
            pending.clone(),
            closed.clone(),
            logs.clone(),
            out.clone(),
            next.clone(),
        );
        tokio::spawn(async move {
            while let Some(Ok(msg)) = stream.next().await {
                let text = match msg {
                    Message::Text(t) => t.to_string(),
                    Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
                    Message::Close(_) => break,
                    _ => continue,
                };
                let Ok(v) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if let Some(id) = v["id"].as_u64() {
                    if let Some(tx) = p.lock().unwrap().remove(&id) {
                        let result = match v.get("error") {
                            Some(e) => Err(e["message"]
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| e.to_string())),
                            None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = tx.send(result);
                    }
                    continue;
                }
                handle_event(&v, &l, &o, &n, &stealth);
            }
            c.store(true, Ordering::SeqCst);
            for (_, tx) in p.lock().unwrap().drain() {
                let _ = tx.send(Err("the browser connection closed".into()));
            }
        });

        Ok(Arc::new(Self {
            out,
            pending,
            next,
            closed,
            logs,
        }))
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Send a command (to a tab when `session` is set) and wait for its result.
    pub async fn call(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value> {
        if self.is_closed() {
            bail!("the browser connection is closed");
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        if self.out.send(msg.to_string()).is_err() {
            // The writer task is gone (its runtime ended); mark closed so the hub reconnects.
            self.closed.store(true, Ordering::SeqCst);
            self.pending.lock().unwrap().remove(&id);
            bail!("the browser connection is closed");
        }
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => bail!("{method}: {e}"),
            Ok(Err(_)) => bail!("{method}: the browser connection closed"),
            Err(_) => {
                // The browser may still execute this command after the timeout, so a retry
                // of a non-idempotent action (Page.navigate, Runtime.evaluate with side
                // effects) could run it twice. Callers should check browser state before
                // retrying, or use idempotent commands only.
                self.pending.lock().unwrap().remove(&id);
                bail!("{method} took longer than {}s", CALL_TIMEOUT.as_secs())
            }
        }
    }

    pub fn take_logs(&self, session: &str, clear: bool) -> Vec<String> {
        let mut logs = self.logs.lock().unwrap();
        match logs.by_session.get_mut(session) {
            Some(q) if clear => q.drain(..).collect(),
            Some(q) => q.iter().cloned().collect(),
            None => vec![],
        }
    }

    pub fn take_detached(&self) -> Vec<String> {
        std::mem::take(&mut self.logs.lock().unwrap().detached)
            .into_iter()
            .collect()
    }

    pub fn take_created(&self) -> Vec<(Option<String>, String)> {
        std::mem::take(&mut self.logs.lock().unwrap().created)
    }
}

fn push(logs: &Mutex<Logs>, session: &str, line: String) {
    let mut l = logs.lock().unwrap();
    let q = l.by_session.entry(session.to_owned()).or_default();
    q.push_back(line);
    while q.len() > LOG_LIMIT {
        q.pop_front();
    }
}

fn send_fire_and_forget(
    out: &mpsc::UnboundedSender<String>,
    next: &AtomicU64,
    session: &str,
    method: &str,
    params: Value,
) {
    let id = next.fetch_add(1, Ordering::SeqCst);
    let mut msg = json!({ "id": id, "method": method, "params": params });
    if !session.is_empty() {
        msg["sessionId"] = json!(session);
    }
    let _ = out.send(msg.to_string());
}

fn handle_event(
    v: &Value,
    logs: &Mutex<Logs>,
    out: &mpsc::UnboundedSender<String>,
    next: &AtomicU64,
    stealth: &StealthOpts,
) {
    let session = v["sessionId"].as_str().unwrap_or("");
    let p = &v["params"];
    match v["method"].as_str().unwrap_or("") {
        "Console.messageAdded" => {
            let m = &p["message"];
            let src = m["source"].as_str().unwrap_or("");
            if matches!(src, "console-api" | "javascript") {
                let lvl = m["level"].as_str().unwrap_or("log");
                let txt = m["text"].as_str().unwrap_or("");
                if !txt.is_empty() {
                    push(logs, session, format!("[{lvl}] {txt}"));
                }
            }
        }
        "Runtime.consoleAPICalled" => {
            let args: Vec<String> = p["args"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|x| {
                            x["value"]
                                .as_str()
                                .map(str::to_owned)
                                .or_else(|| x["description"].as_str().map(str::to_owned))
                                .unwrap_or_else(|| x["value"].to_string())
                        })
                        .collect()
                })
                .unwrap_or_default();
            push(
                logs,
                session,
                format!(
                    "[{}] {}",
                    p["type"].as_str().unwrap_or("log"),
                    args.join(" ")
                ),
            );
        }
        "Runtime.exceptionThrown" => {
            let d = &p["exceptionDetails"];
            let text = d["exception"]["description"]
                .as_str()
                .or(d["text"].as_str())
                .unwrap_or("uncaught exception");
            push(logs, session, format!("[error] {text}"));
        }
        "Page.javascriptDialogOpening" => {
            let kind = p["type"].as_str().unwrap_or("dialog");
            let text = p["message"].as_str().unwrap_or("");
            let default_prompt = p["defaultPrompt"].as_str().unwrap_or("");
            let accept = matches!(kind, "alert" | "beforeunload");
            if accept {
                push(
                    logs,
                    session,
                    format!("[dialog:{kind}] {text} (accepted)"),
                );
            } else {
                push(
                    logs,
                    session,
                    format!("[dialog:{kind}] \"{text}\" (dismissed — {kind} dialogs are not auto-accepted)"),
                );
            }
            // Alerts and beforeunload are accepted so navigation/info isn't blocked.
            // Confirm and prompt are dismissed: destructive confirmations must not be blindly accepted.
            send_fire_and_forget(
                out,
                next,
                session,
                "Page.handleJavaScriptDialog",
                json!({ "accept": accept, "promptText": default_prompt }),
            );
        }
        "Target.attachedToTarget" => {
            if stealth.enabled {
                let kind = p["targetInfo"]["type"].as_str().unwrap_or("");
                if let Some(sid) = p["sessionId"].as_str().filter(|s| !s.is_empty()) {
                    if kind.contains("worker") {
                        send_fire_and_forget(
                            out,
                            next,
                            sid,
                            "Emulation.setAutomationOverride",
                            json!({ "enabled": false }),
                        );
                        send_fire_and_forget(
                            out,
                            next,
                            sid,
                            "Emulation.setLocaleOverride",
                            json!({ "locale": "en-US" }),
                        );
                        send_fire_and_forget(
                            out,
                            next,
                            sid,
                            "Runtime.evaluate",
                            json!({
                                "expression": super::stealth::build_worker_stealth_script(stealth.user_agent.as_deref()),
                                "returnByValue": false
                            }),
                        );
                    } else if kind == "iframe" {
                        let script = super::stealth::build_stealth_script(
                            stealth.headless,
                            stealth.user_agent.as_deref(),
                        );
                        send_fire_and_forget(out, next, sid, "Page.enable", json!({}));
                        send_fire_and_forget(
                            out,
                            next,
                            sid,
                            "Emulation.setAutomationOverride",
                            json!({ "enabled": false }),
                        );
                        send_fire_and_forget(
                            out,
                            next,
                            sid,
                            "Emulation.setLocaleOverride",
                            json!({ "locale": "en-US" }),
                        );
                        send_fire_and_forget(
                            out,
                            next,
                            sid,
                            "Page.addScriptToEvaluateOnNewDocument",
                            json!({ "source": script }),
                        );
                    }
                }
            }
        }
        "Target.targetCreated" => {
            if p["targetInfo"]["type"].as_str() == Some("page") {
                if let Some(tid) = p["targetInfo"]["targetId"].as_str() {
                    let opener = p["targetInfo"]["openerId"].as_str().map(str::to_owned);
                    let mut l = logs.lock().unwrap();
                    l.created.push((opener, tid.to_owned()));
                    if l.created.len() > 64 {
                        l.created.remove(0);
                    }
                }
            }
        }
        "Target.detachedFromTarget" => {
            if let Some(s) = p["sessionId"].as_str() {
                let mut l = logs.lock().unwrap();
                l.detached.push_back(s.to_owned());
                if l.detached.len() > 64 {
                    l.detached.pop_front();
                }
            }
        }
        _ => {}
    }
}
