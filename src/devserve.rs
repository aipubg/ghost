//! Dev mode (`ghost.exe --serve [PORT]`): the real app UI in a normal browser.
//!
//! Ghost runs as usual and also serves its two pages on http://127.0.0.1:PORT,
//! wired to the real backend: `window.ipc.postMessage` becomes a POST to /ipc, and
//! every script Ghost runs in its own windows is pushed to the browser over
//! Server-Sent Events (/events). So keys, voice, MCP, chat and settings all work
//! from localhost while developing, with no release build.
//!
//! Safety: it listens on 127.0.0.1 only, every request must carry a random
//! per-run token, POSTs must come from the page's own origin, and the Host header
//! must be the loopback address (no DNS-rebinding).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result};
use tao::event_loop::EventLoopProxy;

use crate::AppEvent;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    App,
    Float,
}

struct Hub {
    token: String,
    port: u16,
    clients: Mutex<Vec<(Target, Sender<String>)>>,
}

static HUB: OnceLock<Hub> = OnceLock::new();

/// Mirror a script Ghost runs in one of its windows to the browser pages of that kind.
pub fn push(target: Target, js: &str) {
    let Some(hub) = HUB.get() else { return };
    hub.clients
        .lock()
        .unwrap()
        .retain(|(t, tx)| *t != target || tx.send(js.to_owned()).is_ok());
}

/// The browser side: `window.ipc` over fetch, scripts from Ghost over SSE.
fn shim(token: &str, which: &str) -> String {
    format!(
        r#"<script>(function(){{
var T={t},W={w};
window.ipc={{postMessage:function(m){{fetch('/ipc?t='+T+'&w='+W,{{method:'POST',headers:{{'Content-Type':'text/plain'}},body:m}}).catch(function(e){{console.warn('ghost ipc',e)}});}}}};
var es=new EventSource('/events?t='+T+'&w='+W);
es.onmessage=function(e){{try{{(0,eval)(e.data)}}catch(err){{console.warn('ghost dev script',err)}}}};
window.__ghostDev=true;
}})();</script>"#,
        t = serde_json::to_string(token).unwrap_or_default(),
        w = serde_json::to_string(which).unwrap_or_default()
    )
}

/// Put the shim and Ghost's init script first in <head>, so they run before the page.
fn inject(html: &str, token: &str, which: &str, init_script: &str) -> String {
    let head = format!("{}<script>{}</script>", shim(token, which), init_script);
    match html.find("<head>") {
        Some(i) => format!("{}{}{}", &html[..i + 6], head, &html[i + 6..]),
        None => format!("{head}{html}"),
    }
}

/// Start serving. Returns the URL of the main page (token included).
pub fn start(
    port: u16,
    proxy: EventLoopProxy<AppEvent>,
    app_html: String,
    float_html: String,
    init_script: &'static str,
) -> Result<String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .with_context(|| format!("port {port} is busy; try --serve {}", port + 1))?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    HUB.set(Hub {
        token: token.clone(),
        port,
        clients: Mutex::new(Vec::new()),
    })
    .ok()
    .context("dev server already started")?;
    let pages = std::sync::Arc::new((
        inject(&app_html, &token, "app", init_script),
        inject(&float_html, &token, "float", init_script),
    ));
    std::thread::Builder::new()
        .name("ghost-dev".into())
        .spawn(move || {
            for conn in listener.incoming().flatten() {
                let proxy = proxy.clone();
                let pages = pages.clone();
                std::thread::spawn(move || {
                    if let Err(e) = handle(conn, &proxy, &pages) {
                        tracing::debug!("dev server: {e:#}");
                    }
                });
            }
        })?;
    let url = format!("http://127.0.0.1:{port}/?t={token}");
    // ghost.exe is a window app, so printed text is often lost: keep the link in a file too
    // (readable only by this Windows user, like the rest of %APPDATA%\Ghost).
    let _ = std::fs::write(
        crate::config::Config::dir().join("dev-url.txt"),
        format!("{url}\n{}\n", url.replace("/?t=", "/float?t=")),
    );
    Ok(url)
}

struct Req {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    host: String,
    origin: Option<String>,
    body: String,
}

fn read_req(stream: &TcpStream) -> Result<Req> {
    let mut r = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("/").to_owned();
    let (mut host, mut origin, mut len) = (String::new(), None, 0usize);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            let v = v.trim().to_owned();
            match k.trim().to_ascii_lowercase().as_str() {
                "host" => host = v,
                "origin" => origin = Some(v),
                "content-length" => len = v.parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    let mut body = vec![0u8; len.min(8 * 1024 * 1024)];
    r.read_exact(&mut body)?;
    let (path, q) = target.split_once('?').unwrap_or((target.as_str(), ""));
    let query = q
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| {
            (
                k.to_owned(),
                urlencoding::decode(v)
                    .map(|s| s.into_owned())
                    .unwrap_or_default(),
            )
        })
        .collect();
    Ok(Req {
        method,
        path: path.to_owned(),
        query,
        host,
        origin,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn respond(mut s: &TcpStream, status: &str, ctype: &str, body: &[u8]) -> Result<()> {
    write!(s, "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n", body.len())?;
    s.write_all(body)?;
    Ok(())
}

/// Constant-time-ish token compare.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn handle(
    stream: TcpStream,
    proxy: &EventLoopProxy<AppEvent>,
    pages: &(String, String),
) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let req = read_req(&stream)?;
    let hub = HUB.get().context("no hub")?;
    let q = |k: &str| {
        req.query
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
            .unwrap_or("")
    };
    let loopback = [
        format!("127.0.0.1:{}", hub.port),
        format!("localhost:{}", hub.port),
    ];
    if !loopback.contains(&req.host) {
        return respond(&stream, "403 Forbidden", "text/plain", b"wrong host");
    }
    if !same(q("t"), &hub.token) {
        return respond(
            &stream,
            "403 Forbidden",
            "text/plain; charset=utf-8",
            "Open the link Ghost printed when it started (it carries a key).".as_bytes(),
        );
    }
    let which = if q("w") == "float" {
        Target::Float
    } else {
        Target::App
    };
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/app") => respond(
            &stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages.0.as_bytes(),
        ),
        ("GET", "/float") => respond(
            &stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages.1.as_bytes(),
        ),
        ("POST", "/ipc") => {
            let ok_origin = req.origin.as_deref().map_or(false, |o| {
                loopback.iter().any(|h| o == format!("http://{h}"))
            });
            if !ok_origin {
                return respond(&stream, "403 Forbidden", "text/plain", b"wrong origin");
            }
            crate::ipc::handle_message(proxy, req.body, which == Target::App);
            respond(&stream, "204 No Content", "text/plain", b"")
        }
        ("GET", "/events") => {
            let (tx, rx): (Sender<String>, Receiver<String>) = mpsc::channel();
            hub.clients.lock().unwrap().push((which, tx));
            let mut s = &stream;
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\n: connected\n\n")?;
            s.flush()?;
            loop {
                match rx.recv_timeout(Duration::from_secs(15)) {
                    Ok(js) => {
                        let mut msg = String::new();
                        for l in js.split('\n') {
                            msg.push_str("data: ");
                            msg.push_str(l);
                            msg.push('\n');
                        }
                        msg.push('\n');
                        s.write_all(msg.as_bytes())?;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => s.write_all(b": ping\n\n")?,
                    Err(_) => return Ok(()),
                }
                s.flush()?;
            }
        }
        _ => respond(&stream, "404 Not Found", "text/plain", b"not found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shim_goes_first_in_head() {
        let out = inject(
            "<!doctype html><html><head><title>x</title></head></html>",
            "abc",
            "app",
            "window.ghostX=1;",
        );
        let i_shim = out.find("window.ipc=").unwrap();
        let i_init = out.find("window.ghostX=1;").unwrap();
        let i_title = out.find("<title>").unwrap();
        assert!(i_shim < i_init && i_init < i_title);
        assert!(out.contains(r#"var T="abc",W="app""#));
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
    }
}
