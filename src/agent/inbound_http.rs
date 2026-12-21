//! Ghost's inbound listener: webhooks, Gmail push, the Google sign-in return
//! and the A2A endpoint, on 127.0.0.1 (or the LAN when the user turns that on).
//!
//! Each request is capped at 1 MiB, 10 seconds and 32 at a time. Webhooks need a
//! token or HMAC signature, A2A needs a bearer token unless the user turned that
//! off, and the Google sign-in return only answers loopback callers.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use super::inbound::{self, Config, Event, Outcome, A2A_TOKEN, GMAIL_PUSH_TOKEN};
use super::{vault, Shared};

const MAX_BODY: usize = 1 << 20;
const MAX_HEADER_BYTES: u64 = 32 * 1024;
const MAX_ACTIVE: usize = 32;

struct Running {
    addr: SocketAddr,
    lan: bool,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    error: String,
    served: u64,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default)
}

static ACTIVE: AtomicUsize = AtomicUsize::new(0);

pub fn is_running() -> bool {
    state()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .running
        .is_some()
}

pub fn status() -> Value {
    let st = state().lock().unwrap_or_else(|p| p.into_inner());
    match &st.running {
        Some(r) => json!({
            "running": true,
            "port": r.addr.port(),
            "lan": r.lan,
            "local_url": format!("http://127.0.0.1:{}", r.addr.port()),
            "served": st.served,
            "error": st.error,
        }),
        None => json!({ "running": false, "error": st.error, "served": st.served }),
    }
}

fn stop_running(r: &Running) {
    r.stop.store(true, Ordering::SeqCst);
    // Wake the blocking accept() so the thread sees the flag and exits.
    let _ = TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], r.addr.port())),
        Duration::from_millis(300),
    );
}

/// Start, restart or stop the listener to match inbound.json.
pub fn reload() {
    let Some(shared) = inbound::shared() else {
        return;
    };
    let cfg = Config::current(&shared.dir);
    let mut st = state().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(r) = &st.running {
        if cfg.enabled && r.addr.port() == cfg.port && r.lan == cfg.bind_lan {
            return;
        }
        stop_running(r);
        st.running = None;
    }
    st.error.clear();
    if !cfg.enabled {
        return;
    }
    let ip = if cfg.bind_lan {
        [0, 0, 0, 0]
    } else {
        [127, 0, 0, 1]
    };
    // A listener that was just stopped can hold the port for a moment.
    let mut bound = TcpListener::bind(SocketAddr::from((ip, cfg.port)));
    for _ in 0..10 {
        if bound.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        bound = TcpListener::bind(SocketAddr::from((ip, cfg.port)));
    }
    match bound {
        Ok(listener) => {
            let addr = listener
                .local_addr()
                .unwrap_or_else(|_| SocketAddr::from((ip, cfg.port)));
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let spawned = std::thread::Builder::new()
                .name("ghost-inbound".into())
                .spawn(move || serve(listener, flag));
            match spawned {
                Ok(_) => {
                    tracing::info!("inbound listener on {addr}");
                    st.running = Some(Running {
                        addr,
                        lan: cfg.bind_lan,
                        stop,
                    });
                }
                Err(e) => st.error = format!("could not start the listener thread: {e}"),
            }
        }
        Err(e) => {
            st.error = format!("could not listen on port {}: {e}", cfg.port);
            tracing::warn!("inbound: {}", st.error);
        }
    }
}

fn serve(listener: TcpListener, stop: Arc<AtomicBool>) {
    for conn in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = conn else { continue };
        if ACTIVE.load(Ordering::SeqCst) >= MAX_ACTIVE {
            let _ = respond(&stream, 503, "application/json", br#"{"error":"busy"}"#);
            continue;
        }
        ACTIVE.fetch_add(1, Ordering::SeqCst);
        let spawned = std::thread::Builder::new()
            .name("ghost-inbound-req".into())
            .spawn(move || {
                let _done = scopeguard::guard((), |_| {
                    ACTIVE.fetch_sub(1, Ordering::SeqCst);
                });
                if let Err(e) = handle(stream) {
                    tracing::debug!("inbound request: {e:#}");
                }
            });
        if spawned.is_err() {
            ACTIVE.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

// ── HTTP plumbing ────────────────────────────────────────────────────────────

struct Req {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
    peer: SocketAddr,
}

impl Req {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map(|s| s.as_str()).unwrap_or("")
    }

    fn hops(&self) -> u32 {
        self.header("x-ghost-hops").trim().parse().unwrap_or(0)
    }

    fn bearer(&self) -> Option<&str> {
        let v = self.headers.get("authorization")?;
        v.strip_prefix("Bearer ")
            .or_else(|| v.strip_prefix("bearer "))
            .map(str::trim)
    }
}

fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            let dec = |s: &str| {
                urlencoding::decode(&s.replace('+', " "))
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| s.to_owned())
            };
            (dec(k), dec(v))
        })
        .collect()
}

fn read_req(stream: &TcpStream) -> Result<Req> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let peer = stream.peer_addr()?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut head = (&mut reader).take(MAX_HEADER_BYTES);
    let mut line = String::new();
    head.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().context("empty request")?.to_ascii_uppercase();
    let target = parts.next().context("no request target")?.to_owned();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_owned(), parse_query(q)),
        None => (target.clone(), HashMap::new()),
    };
    let mut headers = HashMap::new();
    loop {
        line.clear();
        if head.read_line(&mut line)? == 0 {
            bail!("connection closed inside the headers");
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    if headers.contains_key("transfer-encoding") {
        bail!("chunked bodies are not supported; send Content-Length");
    }
    let len: usize = headers
        .get("content-length")
        .map(|v| v.trim().parse().context("bad Content-Length"))
        .transpose()?
        .unwrap_or(0);
    if len > MAX_BODY {
        bail!("body larger than 1 MiB");
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    Ok(Req {
        method,
        path,
        query,
        headers,
        body,
        peer,
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

fn respond(mut s: &TcpStream, status: u16, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    write!(
        s,
        "HTTP/1.1 {status} {}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n",
        reason(status),
        body.len()
    )?;
    s.write_all(body)?;
    s.flush()
}

type Reply = (u16, &'static str, Vec<u8>);

fn json_reply(status: u16, v: Value) -> Reply {
    (status, "application/json", v.to_string().into_bytes())
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn html_reply(status: u16, title: &str, text: &str) -> Reply {
    let page = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
         <title>{t}</title><body style=\"font:15px system-ui;margin:12vh auto;max-width:34em;\
         padding:0 1em;color-scheme:light dark\"><h1 style=\"font-size:20px\">{t}</h1><p>{x}</p>",
        t = esc(title),
        x = esc(text)
    );
    (status, "text/html; charset=utf-8", page.into_bytes())
}

fn handle(stream: TcpStream) -> Result<()> {
    let Some(shared) = inbound::shared() else {
        return Ok(());
    };
    let req = match read_req(&stream) {
        Ok(r) => r,
        Err(e) => {
            let status = if format!("{e}").contains("1 MiB") {
                413
            } else {
                400
            };
            respond(
                &stream,
                status,
                "application/json",
                json!({ "error": format!("{e:#}") }).to_string().as_bytes(),
            )?;
            return Ok(());
        }
    };
    state().lock().unwrap_or_else(|p| p.into_inner()).served += 1;
    let cfg = Config::current(&shared.dir);
    let (status, ctype, body) = route(&req, &cfg, shared);
    respond(&stream, status, ctype, &body)?;
    Ok(())
}

fn route(req: &Req, cfg: &Config, shared: &Shared) -> Reply {
    let path = req.path.trim_end_matches('/');
    match (req.method.as_str(), path) {
        ("GET", "" | "/health") => json_reply(
            200,
            json!({ "ok": true, "service": "ghost-inbound", "instance": inbound::instance_id() }),
        ),
        ("POST", p) if p.starts_with("/hooks/") => webhook(req, cfg, shared, &p["/hooks/".len()..]),
        ("POST", "/gmail/push") => gmail_push(req, cfg, shared),
        ("GET", "/oauth/gmail") => oauth_gmail(req, shared),
        ("GET", "/.well-known/agent-card.json" | "/.well-known/agent.json") => {
            if !cfg.a2a.enabled {
                return json_reply(404, json!({ "error": "A2A is turned off" }));
            }
            json_reply(200, super::a2a::agent_card(cfg, &base_url(cfg, req)))
        }
        ("POST", "/a2a") => a2a(req, cfg, shared),
        (_, p) if p.starts_with("/hooks/") || p == "/a2a" || p == "/gmail/push" => {
            json_reply(405, json!({ "error": "use POST" }))
        }
        _ => json_reply(404, json!({ "error": "not found" })),
    }
}

fn base_url(cfg: &Config, req: &Req) -> String {
    let public = cfg.a2a.public_url.trim().trim_end_matches('/');
    if !public.is_empty() {
        return public.to_owned();
    }
    let host = req.header("host");
    let safe = !host.is_empty()
        && host.len() <= 255
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '[' | ']'));
    if safe {
        format!("http://{host}")
    } else {
        format!("http://127.0.0.1:{}", cfg.port)
    }
}

// ── Endpoints ────────────────────────────────────────────────────────────────

fn webhook(req: &Req, cfg: &Config, shared: &Shared, id: &str) -> Reply {
    let Some(hook) = cfg.webhooks.iter().find(|h| h.id == id && h.enabled) else {
        return json_reply(404, json!({ "error": "unknown or disabled webhook" }));
    };
    let query_token = req.query.get("token").map(|s| s.as_str());
    if let Err(e) = inbound::verify_webhook(&shared.dir, hook, &req.headers, query_token, &req.body)
    {
        return json_reply(401, json!({ "error": format!("{e:#}") }));
    }
    let raw = String::from_utf8_lossy(&req.body).into_owned();
    let parsed: Option<Value> = serde_json::from_slice(&req.body).ok();
    let text = if hook.prompt.trim().is_empty() {
        parsed
            .as_ref()
            .and_then(|v| serde_json::to_string_pretty(v).ok())
            .unwrap_or(raw)
    } else {
        inbound::render_template(&hook.prompt, &raw, parsed.as_ref(), &req.headers)
    };
    let sender = match req.headers.get("x-github-event") {
        Some(e) => format!("GitHub ({e})"),
        None => format!("webhook {}", hook.id),
    };
    let ev = Event {
        source: "webhook".into(),
        source_id: hook.id.clone(),
        sender,
        subject: if hook.name.is_empty() {
            hook.id.clone()
        } else {
            hook.name.clone()
        },
        text,
        hops: req.hops(),
        origin: req.header("x-ghost-instance").to_owned(),
        context_id: String::new(),
        callback: hook.callback_url.trim().to_owned(),
    };
    outcome_reply(inbound::accept(&shared.db, &shared.dir, ev))
}

fn outcome_reply(r: Result<Outcome>) -> Reply {
    match r {
        Ok(Outcome::Queued { event_id, task_id }) => json_reply(
            202,
            json!({ "accepted": true, "event_id": event_id, "task_id": task_id }),
        ),
        Ok(Outcome::Dropped { event_id, reason }) => json_reply(
            200,
            json!({ "accepted": false, "event_id": event_id, "reason": reason }),
        ),
        Ok(Outcome::Blocked { event_id, reason }) => json_reply(
            429,
            json!({ "accepted": false, "event_id": event_id, "reason": reason }),
        ),
        Err(e) => json_reply(500, json!({ "error": format!("{e:#}") })),
    }
}

fn gmail_push(req: &Req, cfg: &Config, shared: &Shared) -> Reply {
    if !cfg.gmail.enabled || cfg.gmail.mode != "push" {
        return json_reply(404, json!({ "error": "Gmail push is turned off" }));
    }
    let Ok(Some(want)) = vault::get(&shared.dir, GMAIL_PUSH_TOKEN) else {
        return json_reply(401, json!({ "error": "no push token configured" }));
    };
    let given = req.query.get("token").map(|s| s.as_str()).unwrap_or("");
    if !inbound::ct_eq(given.as_bytes(), want.as_bytes()) {
        return json_reply(401, json!({ "error": "bad token" }));
    }
    // Pub/Sub only says "something changed"; the sync reads Gmail history itself.
    super::gmail::request_sync();
    (204, "text/plain", Vec::new())
}

fn oauth_gmail(req: &Req, shared: &Shared) -> Reply {
    if !req.peer.ip().is_loopback() {
        return html_reply(
            403,
            "Not allowed",
            "Google sign-in can only finish on this PC.",
        );
    }
    if let Some(err) = req.query.get("error") {
        return html_reply(
            400,
            "Gmail was not connected",
            &format!("Google said: {err}"),
        );
    }
    let code = req.query.get("code").map(|s| s.as_str()).unwrap_or("");
    let st = req.query.get("state").map(|s| s.as_str()).unwrap_or("");
    if code.is_empty() {
        return html_reply(
            400,
            "Gmail was not connected",
            "Google sent no authorization code.",
        );
    }
    match super::gmail::finish_auth(&shared.dir, code, st) {
        Ok(email) => html_reply(
            200,
            "Gmail connected",
            &format!("Ghost now watches {email}. You can close this tab and go back to Ghost."),
        ),
        Err(e) => html_reply(400, "Gmail was not connected", &format!("{e:#}")),
    }
}

fn a2a(req: &Req, cfg: &Config, shared: &Shared) -> Reply {
    if !cfg.a2a.enabled {
        return json_reply(404, json!({ "error": "A2A is turned off" }));
    }
    if cfg.a2a.require_token {
        let Ok(Some(want)) = vault::get(&shared.dir, A2A_TOKEN) else {
            return json_reply(
                401,
                json!({ "error": "this agent has no access token configured yet" }),
            );
        };
        let ok = req
            .bearer()
            .is_some_and(|given| inbound::ct_eq(given.as_bytes(), want.as_bytes()));
        if !ok {
            return json_reply(401, json!({ "error": "missing or wrong bearer token" }));
        }
    }
    let named = req.header("x-a2a-caller").trim();
    let caller = if !named.is_empty()
        && named.len() <= 64
        && named
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
    {
        named.to_owned()
    } else {
        format!("agent@{}", req.peer.ip())
    };
    json_reply(
        200,
        super::a2a::handle_rpc(
            &shared.dir,
            &shared.db,
            &caller,
            req.hops(),
            req.header("x-ghost-instance"),
            &req.body,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_decoding() {
        let q = parse_query("token=a%2Bb&x=hello+world&flag");
        assert_eq!(q["token"], "a+b");
        assert_eq!(q["x"], "hello world");
        assert_eq!(q["flag"], "");
    }
}
