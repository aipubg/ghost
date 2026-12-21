//! Gmail trigger: Google sign-in on the loopback listener (PKCE), then new
//! mail found through the Gmail history API becomes inbound events. "poll"
//! checks every few minutes; "push" renews a users.watch on a Cloud Pub/Sub
//! topic and syncs when Pub/Sub calls /gmail/push (with a 30-minute safety poll).
//! Read-only scope: Ghost never changes the mailbox from here.

use anyhow::{bail, Context, Result};
use base64::Engine;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use super::db::Db;
use super::inbound::{self, Config, Event, Gmail, GMAIL_REFRESH, GMAIL_SECRET};
use super::text::{html_to_text, preview, unix_ms};
use super::vault;

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const SCOPE: &str = "https://www.googleapis.com/auth/gmail.readonly";
const MAX_PER_SYNC: usize = 20;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

struct Pending {
    state: String,
    verifier: String,
    redirect: String,
    client_id: String,
    at: i64,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static TOKEN: Mutex<Option<(String, i64)>> = Mutex::new(None);
static WANT_SYNC: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);

/// Pub/Sub said the mailbox changed: sync on the next tick.
pub fn request_sync() {
    WANT_SYNC.store(true, Ordering::SeqCst);
}

fn client() -> Result<Client> {
    Ok(Client::builder().timeout(Duration::from_secs(25)).build()?)
}

fn enc(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

fn json_id(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn google_error(v: &Value, what: &str) -> String {
    let detail = v["error"]["message"]
        .as_str()
        .or_else(|| v["error_description"].as_str())
        .or_else(|| v["error"].as_str());
    match detail {
        Some(d) => format!("{what}: {d}"),
        None => what.to_owned(),
    }
}

/// The Google consent URL to open in the browser.
pub fn begin_auth(dir: &Path) -> Result<String> {
    let cfg = Config::load(dir)?;
    let client_id = cfg.gmail.client_id.trim();
    if client_id.is_empty() {
        bail!(
            "Paste your Google OAuth client ID first (Google Cloud → Credentials → Desktop app)."
        );
    }
    if vault::get(dir, GMAIL_SECRET)?.is_none() {
        bail!("Save the OAuth client secret first.");
    }
    if !super::inbound_http::is_running() {
        bail!("Turn on Ghost's inbound listener first; Google returns to it after sign-in.");
    }
    let redirect = format!("http://127.0.0.1:{}/oauth/gmail", cfg.port);
    let verifier = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    let state = uuid::Uuid::new_v4().simple().to_string();
    let url = format!(
        "{AUTH_URL}?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline\
         &prompt=consent&state={state}&code_challenge={challenge}&code_challenge_method=S256",
        enc(client_id),
        enc(&redirect),
        enc(SCOPE)
    );
    *PENDING.lock().unwrap_or_else(|p| p.into_inner()) = Some(Pending {
        state,
        verifier,
        redirect,
        client_id: client_id.to_owned(),
        at: unix_ms(),
    });
    Ok(url)
}

/// Finish sign-in from the loopback redirect; returns the connected address.
pub fn finish_auth(dir: &Path, code: &str, state: &str) -> Result<String> {
    let p = PENDING
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
        .context("No Gmail sign-in is in progress; start it again from Ghost.")?;
    if !inbound::ct_eq(p.state.as_bytes(), state.as_bytes()) {
        bail!("the sign-in did not match the one Ghost started; start again");
    }
    if unix_ms() - p.at > 15 * 60_000 {
        bail!("the sign-in took too long; start again");
    }
    let secret = vault::get(dir, GMAIL_SECRET)?.context("the OAuth client secret is missing")?;
    let resp: Value = client()?
        .post(TOKEN_URL)
        .form(&[
            ("code", code),
            ("client_id", p.client_id.as_str()),
            ("client_secret", secret.as_str()),
            ("redirect_uri", p.redirect.as_str()),
            ("grant_type", "authorization_code"),
            ("code_verifier", p.verifier.as_str()),
        ])
        .send()?
        .json()?;
    let refresh = resp["refresh_token"]
        .as_str()
        .with_context(|| google_error(&resp, "Google returned no refresh token"))?;
    vault::set(dir, GMAIL_REFRESH, refresh)?;
    let access = resp["access_token"]
        .as_str()
        .context("Google returned no access token")?
        .to_owned();
    let expires = unix_ms() + resp["expires_in"].as_i64().unwrap_or(3600) * 1000 - 60_000;
    *TOKEN.lock().unwrap_or_else(|p| p.into_inner()) = Some((access.clone(), expires));
    let (code, profile) = api(&client()?, &format!("{API}/profile"), &access)?;
    if !(200..300).contains(&code) {
        bail!(google_error(&profile, "could not read the Gmail profile"));
    }
    let email = profile["emailAddress"].as_str().unwrap_or("").to_owned();
    let history = json_id(&profile["historyId"]);
    save_progress(dir, |g| {
        g.account = email.clone();
        g.history_id = history;
        g.watch_expires = 0;
        g.last_error.clear();
    })?;
    Ok(email)
}

fn access_token(dir: &Path, cfg: &Config) -> Result<String> {
    if let Some((t, exp)) = TOKEN.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        if exp > unix_ms() {
            return Ok(t);
        }
    }
    let refresh = vault::get(dir, GMAIL_REFRESH)?.context("Gmail is not signed in yet")?;
    let secret = vault::get(dir, GMAIL_SECRET)?.context("the OAuth client secret is missing")?;
    let resp: Value = client()?
        .post(TOKEN_URL)
        .form(&[
            ("client_id", cfg.gmail.client_id.trim()),
            ("client_secret", secret.as_str()),
            ("refresh_token", refresh.as_str()),
            ("grant_type", "refresh_token"),
        ])
        .send()?
        .json()?;
    let token = resp["access_token"]
        .as_str()
        .with_context(|| google_error(&resp, "could not refresh the Gmail sign-in"))?
        .to_owned();
    let expires = unix_ms() + resp["expires_in"].as_i64().unwrap_or(3600) * 1000 - 60_000;
    *TOKEN.lock().unwrap_or_else(|p| p.into_inner()) = Some((token.clone(), expires));
    Ok(token)
}

/// GET a Gmail API URL; returns the HTTP status and JSON body.
fn api(client: &Client, url: &str, token: &str) -> Result<(u16, Value)> {
    let r = client.get(url).bearer_auth(token).send()?;
    let code = r.status().as_u16();
    let v: Value = r.json().unwrap_or(Value::Null);
    Ok((code, v))
}

fn save_progress(dir: &Path, f: impl FnOnce(&mut Gmail)) -> Result<()> {
    let mut cfg = Config::load(dir)?;
    f(&mut cfg.gmail);
    cfg.save(dir)
}

fn header(m: &Value, name: &str) -> String {
    m["payload"]["headers"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|h| {
            h["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .and_then(|h| h["value"].as_str())
        .unwrap_or("")
        .to_owned()
}

fn decode_part(data: &str) -> Option<String> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(data.trim_end_matches('='))
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn body_text(payload: &Value) -> String {
    fn walk(p: &Value, plain: &mut String, html: &mut String) {
        let mime = p["mimeType"].as_str().unwrap_or("");
        if let Some(text) = p["body"]["data"].as_str().and_then(decode_part) {
            if mime == "text/plain" && plain.is_empty() {
                *plain = text;
            } else if mime == "text/html" && html.is_empty() {
                *html = text;
            }
        }
        for c in p["parts"].as_array().into_iter().flatten() {
            walk(c, plain, html);
        }
    }
    let (mut plain, mut html) = (String::new(), String::new());
    walk(payload, &mut plain, &mut html);
    if !plain.trim().is_empty() {
        plain
    } else if !html.is_empty() {
        html_to_text(&html)
    } else {
        String::new()
    }
}

/// Fetch mail added since the last sync and hand each new message to inbound.
pub fn sync(dir: &Path, db: &Db) -> Result<String> {
    let cfg = Config::load(dir)?;
    let g = &cfg.gmail;
    if !g.enabled {
        bail!("the Gmail trigger is off");
    }
    let token = access_token(dir, &cfg)?;
    let c = client()?;
    if g.history_id.is_empty() {
        let (code, p) = api(&c, &format!("{API}/profile"), &token)?;
        if !(200..300).contains(&code) {
            bail!(google_error(&p, "could not read the Gmail profile"));
        }
        let hid = json_id(&p["historyId"]);
        let email = p["emailAddress"].as_str().unwrap_or("").to_owned();
        save_progress(dir, |gm| {
            gm.history_id = hid;
            if gm.account.is_empty() {
                gm.account = email;
            }
            gm.last_sync = unix_ms();
            gm.last_error.clear();
        })?;
        return Ok("Baseline recorded; mail that arrives from now on will be handled.".into());
    }
    let label = if g.label.trim().is_empty() {
        "INBOX"
    } else {
        g.label.trim()
    };
    let mut ids: Vec<String> = Vec::new();
    let mut newest = g.history_id.clone();
    let mut page = String::new();
    for _ in 0..5 {
        let mut url = format!(
            "{API}/history?startHistoryId={}&historyTypes=messageAdded&labelId={}&maxResults=100",
            enc(&g.history_id),
            enc(label)
        );
        if !page.is_empty() {
            url.push_str(&format!("&pageToken={}", enc(&page)));
        }
        let (code, v) = api(&c, &url, &token)?;
        if code == 404 {
            let (_, p) = api(&c, &format!("{API}/profile"), &token)?;
            let hid = json_id(&p["historyId"]);
            save_progress(dir, |gm| {
                gm.history_id = hid;
                gm.last_sync = unix_ms();
            })?;
            return Ok("Gmail history was too old; started again from now.".into());
        }
        if !(200..300).contains(&code) {
            bail!(google_error(&v, "Gmail history request failed"));
        }
        let hid = json_id(&v["historyId"]);
        if !hid.is_empty() {
            newest = hid;
        }
        for h in v["history"].as_array().into_iter().flatten() {
            for m in h["messagesAdded"].as_array().into_iter().flatten() {
                if let Some(id) = m["message"]["id"].as_str() {
                    if !ids.iter().any(|x| x == id) {
                        ids.push(id.to_owned());
                    }
                }
            }
        }
        match v["nextPageToken"].as_str() {
            Some(t) => page = t.to_owned(),
            None => break,
        }
    }
    let account = g.account.trim().to_lowercase();
    let (mut handled, mut skipped) = (0usize, 0usize);
    for id in ids.iter().take(MAX_PER_SYNC) {
        let (code, m) = api(
            &c,
            &format!("{API}/messages/{}?format=full", enc(id)),
            &token,
        )?;
        if code == 404 {
            continue;
        }
        if !(200..300).contains(&code) {
            bail!(google_error(&m, "could not read a message"));
        }
        let labels: Vec<&str> = m["labelIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let own = labels.iter().any(|l| matches!(*l, "SENT" | "DRAFT"));
        let noise = labels.iter().any(|l| {
            matches!(
                *l,
                "CATEGORY_PROMOTIONS" | "CATEGORY_SOCIAL" | "SPAM" | "TRASH"
            )
        });
        let from = header(&m, "From");
        // Auto-replies and our own mail would start mail loops.
        let auto = header(&m, "Auto-Submitted");
        let automated = (!auto.is_empty() && !auto.eq_ignore_ascii_case("no"))
            || !header(&m, "X-Autoreply").is_empty();
        if own
            || automated
            || !labels.contains(&label)
            || (g.skip_promotions && noise)
            || (!account.is_empty() && from.to_lowercase().contains(&account))
        {
            skipped += 1;
            continue;
        }
        let mut text = body_text(&m["payload"]);
        if text.trim().is_empty() {
            text = m["snippet"].as_str().unwrap_or("").to_owned();
        }
        let ev = Event {
            source: "gmail".into(),
            source_id: g.account.clone(),
            sender: from,
            subject: header(&m, "Subject"),
            text,
            context_id: m["threadId"].as_str().unwrap_or("").to_owned(),
            ..Default::default()
        };
        inbound::accept(db, dir, ev)?;
        handled += 1;
    }
    let more = ids.len().saturating_sub(MAX_PER_SYNC);
    save_progress(dir, |gm| {
        gm.history_id = newest;
        gm.last_sync = unix_ms();
        gm.last_error.clear();
    })?;
    Ok(format!(
        "{handled} new email(s) handed to Ghost, {skipped} skipped{}",
        if more > 0 {
            format!(", {more} older ones left out")
        } else {
            String::new()
        }
    ))
}

fn ensure_watch(dir: &Path, cfg: &Config) -> Result<()> {
    let g = &cfg.gmail;
    if g.mode != "push" || g.watch_expires > unix_ms() + DAY_MS {
        return Ok(());
    }
    let token = access_token(dir, cfg)?;
    let label = if g.label.trim().is_empty() {
        "INBOX"
    } else {
        g.label.trim()
    };
    let r = client()?
        .post(format!("{API}/watch"))
        .bearer_auth(&token)
        .json(&json!({
            "topicName": g.topic.trim(),
            "labelIds": [label],
            "labelFilterBehavior": "INCLUDE",
        }))
        .send()?;
    let ok = r.status().is_success();
    let v: Value = r.json().unwrap_or(Value::Null);
    if !ok {
        bail!(google_error(
            &v,
            "Gmail watch failed (the Pub/Sub topic must let gmail-api-push@system.gserviceaccount.com publish)"
        ));
    }
    let exp = json_id(&v["expiration"])
        .parse::<i64>()
        .unwrap_or_else(|_| unix_ms() + 6 * DAY_MS);
    let hid = json_id(&v["historyId"]);
    save_progress(dir, |gm| {
        gm.watch_expires = exp;
        if gm.history_id.is_empty() {
            gm.history_id = hid;
        }
    })
}

fn note_error(dir: &Path, e: &anyhow::Error) {
    let msg = format!("{e:#}");
    tracing::warn!("gmail trigger: {msg}");
    let _ = save_progress(dir, |gm| {
        gm.last_error = preview(&msg, 300);
        gm.last_sync = unix_ms();
    });
}

/// Called every few seconds by the background runner (blocking).
pub fn tick(dir: &Path, db: &Db) {
    let cfg = Config::current(dir);
    let g = &cfg.gmail;
    if !g.enabled || g.account.is_empty() {
        WANT_SYNC.store(false, Ordering::SeqCst);
        return;
    }
    let now = unix_ms();
    let interval = if g.mode == "push" {
        30 * 60_000
    } else {
        i64::from(g.poll_minutes.clamp(1, 240)) * 60_000
    };
    let watch_due = g.mode == "push" && g.watch_expires <= now + DAY_MS;
    let sync_due = WANT_SYNC.load(Ordering::SeqCst) || now - g.last_sync >= interval;
    if !watch_due && !sync_due {
        return;
    }
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let _busy = scopeguard::guard((), |_| BUSY.store(false, Ordering::SeqCst));
    if watch_due {
        if let Err(e) = ensure_watch(dir, &cfg) {
            note_error(dir, &e);
            return;
        }
    }
    if sync_due {
        WANT_SYNC.store(false, Ordering::SeqCst);
        if let Err(e) = sync(dir, db) {
            note_error(dir, &e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_plain_text_from_multipart() {
        let enc = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s);
        let payload = json!({
            "mimeType": "multipart/alternative",
            "parts": [
                { "mimeType": "text/html", "body": { "data": enc("<p>Hi <b>there</b></p>") } },
                { "mimeType": "text/plain", "body": { "data": enc("Hi there") } }
            ]
        });
        assert_eq!(body_text(&payload), "Hi there");
        let html_only =
            json!({ "mimeType": "text/html", "body": { "data": enc("<p>Only html</p>") } });
        assert!(body_text(&html_only).contains("Only html"));
    }
}
