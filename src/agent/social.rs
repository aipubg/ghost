//! Social publishing: real publishers, no faked posts.
//!
//! * limits and counting per network (`Platform::maxContentLength`,
//!   `recommendedAiContentLength`, hashtag caps; X weighted length with every
//!   URL = 23, Bluesky graphemes, Mastodon URLs = 23);
//! * long text is split into a numbered thread where the network has replies;
//! * real publishing: Bluesky (AT Protocol session + createRecord with link,
//!   tag and mention facets), Mastodon (statuses + Idempotency-Key), Telegram
//!   (Bot API sendMessage), Discord (webhook); X, Threads and LinkedIn go
//!   through Ghost's own logged-in browser with their compose-intent pages;
//! * queue slots (posting schedule): weekday times, next free slot;
//! * ideas board (stages) and RSS/Atom feed syndication.
//!
//! Credentials live in the DPAPI vault: `ghost.exe --set-key bluesky`
//! ("handle app-password [pds-url]"), `mastodon` ("https://instance token"),
//! `telegram` ("bot-token chat-id"), `discord` (webhook URL).

use anyhow::{bail, Context, Result};
use chrono::{Datelike, Local, NaiveDate, NaiveTime, TimeZone};
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;

use super::db::Db;
use super::text::{decode_entities, html_to_text, preview, sha256_hex, unix_ms};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Count {
    /// twitter-text v3 weighted length, URLs = 23.
    XWeighted,
    Graphemes,
    /// Code points, every URL = 23 (Mastodon).
    CharsUrl23,
    Chars,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Route {
    Api,
    /// Compose-intent page opened in Ghost's browser, then the Post button.
    Intent(&'static str),
    /// Only through the browser tools (no API login, or media required).
    Browser,
}

#[derive(Debug)]
pub struct Platform {
    pub id: &'static str,
    pub name: &'static str,
    pub max: usize,
    pub recommended: usize,
    pub max_hashtags: Option<usize>,
    pub count: Count,
    pub threads: bool,
    pub route: Route,
    pub note: &'static str,
}

pub const PLATFORMS: &[Platform] = &[
    Platform {
        id: "x",
        name: "X",
        max: 280,
        recommended: 220,
        max_hashtags: None,
        count: Count::XWeighted,
        threads: false,
        route: Route::Intent("https://x.com/intent/post?text="),
        note: "",
    },
    Platform {
        id: "bluesky",
        name: "Bluesky",
        max: 300,
        recommended: 220,
        max_hashtags: None,
        count: Count::Graphemes,
        threads: true,
        route: Route::Api,
        note: "",
    },
    Platform {
        id: "mastodon",
        name: "Mastodon",
        max: 500,
        recommended: 300,
        max_hashtags: None,
        count: Count::CharsUrl23,
        threads: true,
        route: Route::Api,
        note: "",
    },
    Platform {
        id: "threads",
        name: "Threads",
        max: 500,
        recommended: 300,
        max_hashtags: None,
        count: Count::Chars,
        threads: false,
        route: Route::Intent("https://www.threads.net/intent/post?text="),
        note: "",
    },
    Platform {
        id: "linkedin",
        name: "LinkedIn",
        max: 3000,
        recommended: 1200,
        max_hashtags: None,
        count: Count::Chars,
        threads: false,
        route: Route::Intent("https://www.linkedin.com/feed/?shareActive=true&text="),
        note: "",
    },
    Platform {
        id: "facebook",
        name: "Facebook",
        max: 10000,
        recommended: 280,
        max_hashtags: None,
        count: Count::Chars,
        threads: false,
        route: Route::Browser,
        note: "",
    },
    Platform {
        id: "instagram",
        name: "Instagram",
        max: 2200,
        recommended: 600,
        max_hashtags: Some(5),
        count: Count::Chars,
        threads: false,
        route: Route::Browser,
        note: "needs an image or video",
    },
    Platform {
        id: "telegram",
        name: "Telegram",
        max: 4096,
        recommended: 400,
        max_hashtags: None,
        count: Count::Chars,
        threads: true,
        route: Route::Api,
        note: "",
    },
    Platform {
        id: "discord",
        name: "Discord",
        max: 2000,
        recommended: 280,
        max_hashtags: None,
        count: Count::Chars,
        threads: true,
        route: Route::Api,
        note: "",
    },
    Platform {
        id: "tiktok",
        name: "TikTok",
        max: 2200,
        recommended: 150,
        max_hashtags: None,
        count: Count::Chars,
        threads: false,
        route: Route::Browser,
        note: "needs a video",
    },
    Platform {
        id: "youtube",
        name: "YouTube Shorts",
        max: 5000,
        recommended: 300,
        max_hashtags: None,
        count: Count::Chars,
        threads: false,
        route: Route::Browser,
        note: "needs a video",
    },
    Platform {
        id: "pinterest",
        name: "Pinterest",
        max: 800,
        recommended: 200,
        max_hashtags: None,
        count: Count::Chars,
        threads: false,
        route: Route::Browser,
        note: "needs an image",
    },
    Platform {
        id: "googlebusiness",
        name: "Google Business",
        max: 1500,
        recommended: 300,
        max_hashtags: None,
        count: Count::Chars,
        threads: false,
        route: Route::Browser,
        note: "",
    },
];

pub fn platform(id: &str) -> Result<&'static Platform> {
    let id = id.trim().to_ascii_lowercase().replace([' ', '-', '_'], "");
    let id = match id.as_str() {
        "twitter" => "x",
        "bsky" => "bluesky",
        "fb" => "facebook",
        "ig" => "instagram",
        "google" | "gbp" => "googlebusiness",
        other => other,
    }
    .to_owned();
    PLATFORMS.iter().find(|p| p.id == id).with_context(|| {
        format!(
            "unknown network {id:?}; use {}",
            PLATFORMS
                .iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

static URL: Lazy<Regex> = Lazy::new(|| Regex::new(r#"https?://[^\s<>"]+"#).unwrap());
static HASHTAG: Lazy<Regex> = Lazy::new(|| Regex::new(r"#[^\s\p{P}]+").unwrap());
static MENTION: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"@(?:[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?\.)+[a-zA-Z](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?").unwrap()
});

/// URL matches with trailing punctuation trimmed.
fn urls(text: &str) -> Vec<(usize, usize)> {
    URL.find_iter(text)
        .map(|m| {
            let s = m
                .as_str()
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '\'', '"', ']']);
            (m.start(), m.start() + s.len())
        })
        .collect()
}

fn x_light(c: char) -> bool {
    matches!(c as u32, 0..=4351 | 8192..=8205 | 8208..=8223 | 8242..=8247)
}

/// Length as the network counts it.
pub fn count(p: &Platform, text: &str) -> usize {
    let text = text.trim();
    let mut rest = String::with_capacity(text.len());
    let mut url_count = 0;
    let mut last = 0;
    if matches!(p.count, Count::XWeighted | Count::CharsUrl23) {
        for (s, e) in urls(text) {
            rest.push_str(&text[last..s]);
            last = e;
            url_count += 1;
        }
    }
    rest.push_str(&text[last..]);
    let body = if matches!(p.count, Count::XWeighted | Count::CharsUrl23) {
        rest.as_str()
    } else {
        text
    };
    let n = match p.count {
        Count::XWeighted => body
            .graphemes(true)
            .map(|g| {
                if g.chars().all(x_light) {
                    g.chars().count()
                } else {
                    2
                }
            })
            .sum(),
        Count::Graphemes => body.graphemes(true).count(),
        Count::CharsUrl23 | Count::Chars => body.chars().count(),
    };
    n + url_count * 23
}

pub fn hashtags(text: &str) -> usize {
    HASHTAG.find_iter(text).count()
}

/// Split text into parts that each fit (numbered "1/3" when more than one).
pub fn split_thread(p: &Platform, text: &str) -> Vec<String> {
    let text = text.trim();
    if count(p, text) <= p.max {
        return vec![text.to_owned()];
    }
    let budget = p.max.saturating_sub(7).max(20);
    let mut pieces: Vec<String> = vec![];
    // Sentences (keeping their ending), then words, then characters.
    let sentence = Regex::new(r"[^.!?।\n]+[.!?।]*\s*|\n+").unwrap();
    for s in sentence.find_iter(text).map(|m| m.as_str()) {
        if count(p, s) <= budget {
            pieces.push(s.to_owned());
            continue;
        }
        for w in s.split_inclusive(' ') {
            if count(p, w) <= budget {
                pieces.push(w.to_owned());
            } else {
                let g: Vec<&str> = w.graphemes(true).collect();
                for chunk in g.chunks(budget.max(1) / 2) {
                    pieces.push(chunk.concat());
                }
            }
        }
    }
    let mut parts: Vec<String> = vec![];
    let mut cur = String::new();
    for piece in pieces {
        let candidate = format!("{cur}{piece}");
        if !cur.is_empty() && count(p, &candidate) > budget {
            parts.push(cur.trim().to_owned());
            cur = piece.trim_start().to_owned();
        } else {
            cur = candidate;
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur.trim().to_owned());
    }
    let n = parts.len();
    parts
        .into_iter()
        .enumerate()
        .map(|(i, s)| format!("{s} {}/{n}", i + 1))
        .collect()
}

/// `social_check` report.
pub fn check(text: &str, ids: &[String]) -> Result<String> {
    let mut out = vec![];
    for id in ids {
        let p = platform(id)?;
        let n = count(p, text);
        let mut line = format!("{}: {n}/{} ", p.name, p.max);
        if n > p.max {
            if p.threads {
                line.push_str(&format!(
                    "— too long; Ghost will post it as a thread of {}",
                    split_thread(p, text).len()
                ));
            } else {
                line.push_str(&format!("— {} over the limit, shorten it", n - p.max));
            }
        } else if n > p.recommended {
            line.push_str(&format!(
                "— fits; posts of about {} or fewer usually do better",
                p.recommended
            ));
        } else {
            line.push_str("— fits");
        }
        if let Some(cap) = p.max_hashtags {
            let h = hashtags(text);
            if h > cap {
                line.push_str(&format!("; {h} hashtags, {} allows {cap}", p.name));
            }
        }
        if !p.note.is_empty() {
            line.push_str(&format!("; {}", p.note));
        }
        line.push_str(match p.route {
            Route::Api => " [posts directly]",
            Route::Intent(_) => " [posts through Ghost's browser]",
            Route::Browser => " [post it yourself with the browser tools]",
        });
        out.push(line);
    }
    Ok(out.join("\n"))
}

// ── Credentials ─────────────────────────────────────────────────────────────

fn cred(dir: &Path, name: &str) -> Result<Vec<String>> {
    let v = super::vault::get(dir, name)?.with_context(|| {
        format!(
            "no {name} login saved; run: ghost.exe --set-key {name}{}",
            match name {
                "bluesky" =>
                    "  (paste: handle app-password, e.g. me.bsky.social abcd-efgh-ijkl-mnop)",
                "mastodon" => "  (paste: instance-url access-token)",
                "telegram" => "  (paste: bot-token chat-id)",
                "discord" => "  (paste the channel's webhook URL)",
                _ => "",
            }
        )
    })?;
    Ok(v.split_whitespace().map(str::to_owned).collect())
}

fn http() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("Ghost/0.1")
        .build()?)
}

fn base(url: &str) -> Result<String> {
    let allow_local = std::env::var("GHOST_ALLOW_LOCAL_URLS").as_deref() == Ok("1");
    let u = super::text::validate_http_url_with(url, allow_local)?;
    if u.scheme() != "https" && !allow_local {
        bail!("{url} must use https");
    }
    Ok(url.trim().trim_end_matches('/').to_owned())
}

/// Error text from an API response, with nothing secret in it.
async fn api_error(what: &str, resp: reqwest::Response) -> anyhow::Error {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let msg = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|v| {
            v["message"]
                .as_str()
                .or(v["error"].as_str())
                .or(v["description"].as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| preview(&body, 200));
    anyhow::anyhow!(
        "{what} answered HTTP {status}: {}",
        super::shield::redact(&msg)
    )
}

#[derive(Debug, Clone, Serialize)]
pub struct Published {
    pub network: String,
    pub parts: usize,
    pub url: String,
}

async fn bluesky(dir: &Path, parts: &[String]) -> Result<Published> {
    let c = cred(dir, "bluesky")?;
    let (Some(handle), Some(password)) = (c.first(), c.get(1)) else {
        bail!("the bluesky login must be: handle app-password")
    };
    let pds = base(
        c.get(2)
            .map(String::as_str)
            .unwrap_or("https://bsky.social"),
    )?;
    let client = http()?;
    let resp = client
        .post(format!("{pds}/xrpc/com.atproto.server.createSession"))
        .json(&json!({ "identifier": handle, "password": password }))
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(api_error("Bluesky login", resp).await);
    }
    let s: Value = resp.json().await?;
    let (jwt, did) = (
        s["accessJwt"].as_str().context("no Bluesky session")?,
        s["did"].as_str().context("no Bluesky account id")?,
    );
    let shown_handle = s["handle"].as_str().unwrap_or(handle).to_owned();
    let mut root: Option<Value> = None;
    let mut parent: Option<Value> = None;
    let mut first_url = String::new();
    for text in parts {
        let mut record = json!({ "$type": "app.bsky.feed.post", "text": text, "createdAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true) });
        let facets = bluesky_facets(&client, &pds, text).await;
        if !facets.is_empty() {
            record["facets"] = json!(facets);
        }
        if let (Some(r), Some(p)) = (&root, &parent) {
            record["reply"] = json!({ "root": r, "parent": p });
        }
        let resp = client
            .post(format!("{pds}/xrpc/com.atproto.repo.createRecord"))
            .bearer_auth(jwt)
            .json(&json!({ "repo": did, "collection": "app.bsky.feed.post", "record": record }))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(api_error("Bluesky", resp).await);
        }
        let v: Value = resp.json().await?;
        let r = json!({ "uri": v["uri"], "cid": v["cid"] });
        if root.is_none() {
            root = Some(r.clone());
            let rkey = v["uri"]
                .as_str()
                .unwrap_or("")
                .rsplit('/')
                .next()
                .unwrap_or("");
            first_url = format!("https://bsky.app/profile/{shown_handle}/post/{rkey}");
        }
        parent = Some(r);
    }
    Ok(Published {
        network: "Bluesky".into(),
        parts: parts.len(),
        url: first_url,
    })
}

/// Link, tag and mention facets with UTF-8 byte offsets.
async fn bluesky_facets(client: &reqwest::Client, pds: &str, text: &str) -> Vec<Value> {
    let mut f = vec![];
    for (s, e) in urls(text) {
        f.push(json!({ "index": { "byteStart": s, "byteEnd": e }, "features": [{ "$type": "app.bsky.richtext.facet#link", "uri": &text[s..e] }] }));
    }
    for m in HASHTAG.find_iter(text) {
        f.push(json!({ "index": { "byteStart": m.start(), "byteEnd": m.end() }, "features": [{ "$type": "app.bsky.richtext.facet#tag", "tag": &m.as_str()[1..] }] }));
    }
    for m in MENTION.find_iter(text) {
        let handle = &m.as_str()[1..];
        let did = match client
            .get(format!("{pds}/xrpc/com.atproto.identity.resolveHandle"))
            .query(&[("handle", handle)])
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r
                .json::<Value>()
                .await
                .ok()
                .and_then(|v| v["did"].as_str().map(str::to_owned)),
            _ => None,
        };
        if let Some(did) = did {
            f.push(json!({ "index": { "byteStart": m.start(), "byteEnd": m.end() }, "features": [{ "$type": "app.bsky.richtext.facet#mention", "did": did }] }));
        }
    }
    f
}

async fn mastodon(dir: &Path, parts: &[String]) -> Result<Published> {
    let c = cred(dir, "mastodon")?;
    let (Some(instance), Some(token)) = (c.first(), c.get(1)) else {
        bail!("the mastodon login must be: instance-url access-token")
    };
    let instance = base(instance)?;
    let client = http()?;
    let batch = uuid::Uuid::new_v4().to_string();
    let mut reply_to: Option<String> = None;
    let mut first_url = String::new();
    for (i, text) in parts.iter().enumerate() {
        let mut body = json!({ "status": text, "visibility": "public" });
        if let Some(id) = &reply_to {
            body["in_reply_to_id"] = json!(id);
        }
        let resp = client
            .post(format!("{instance}/api/v1/statuses"))
            .bearer_auth(token)
            .header(
                "Idempotency-Key",
                sha256_hex(format!("{batch}:{i}").as_bytes()),
            )
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(api_error("Mastodon", resp).await);
        }
        let v: Value = resp.json().await?;
        if first_url.is_empty() {
            first_url = v["url"].as_str().unwrap_or("").to_owned();
        }
        reply_to = v["id"].as_str().map(str::to_owned);
    }
    Ok(Published {
        network: "Mastodon".into(),
        parts: parts.len(),
        url: first_url,
    })
}

async fn telegram(dir: &Path, parts: &[String]) -> Result<Published> {
    let c = cred(dir, "telegram")?;
    let (Some(token), Some(chat)) = (c.first(), c.get(1)) else {
        bail!("the telegram login must be: bot-token chat-id")
    };
    let api = base(
        &std::env::var("GHOST_TELEGRAM_API").unwrap_or_else(|_| "https://api.telegram.org".into()),
    )?;
    let client = http()?;
    let mut url = String::new();
    for text in parts {
        let resp = client
            .post(format!("{api}/bot{token}/sendMessage"))
            .json(&json!({ "chat_id": chat, "text": text }))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(api_error("Telegram", resp).await);
        }
        let v: Value = resp.json().await?;
        if url.is_empty() {
            if let (Some(user), Some(id)) = (
                v["result"]["chat"]["username"].as_str(),
                v["result"]["message_id"].as_i64(),
            ) {
                url = format!("https://t.me/{user}/{id}");
            } else {
                url = format!("message {} in chat {chat}", v["result"]["message_id"]);
            }
        }
    }
    Ok(Published {
        network: "Telegram".into(),
        parts: parts.len(),
        url,
    })
}

async fn discord(dir: &Path, parts: &[String]) -> Result<Published> {
    let c = cred(dir, "discord")?;
    let hook = base(
        c.first()
            .context("the discord login must be a webhook URL")?,
    )?;
    let client = http()?;
    let mut url = String::new();
    for text in parts {
        let resp = client
            .post(format!("{hook}?wait=true"))
            .json(&json!({ "content": text }))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(api_error("Discord", resp).await);
        }
        let v: Value = resp.json().await?;
        if url.is_empty() {
            url = format!(
                "message {} in channel {}",
                v["id"].as_str().unwrap_or("?"),
                v["channel_id"].as_str().unwrap_or("?")
            );
        }
    }
    Ok(Published {
        network: "Discord".into(),
        parts: parts.len(),
        url,
    })
}

/// Open the network's compose page in Ghost's browser and press its Post button.
async fn via_intent(
    hub: &crate::ghosttab::Hub,
    dir: &Path,
    p: &Platform,
    prefix: &str,
    text: &str,
) -> Result<Published> {
    let text_of = |o: crate::ghosttab::Out| match o {
        crate::ghosttab::Out::Text(t) => t,
        crate::ghosttab::Out::Image { text, .. } => text,
    };
    let url = format!("{prefix}{}", urlencoding::encode(text));
    let now = text_of(
        hub.run(dir, "browser_navigate", &json!({ "url": url }))
            .await?,
    );
    let low = now.to_ascii_lowercase();
    if [
        "/login",
        "/i/flow",
        "signin",
        "sign in",
        "log in",
        "/checkpoint",
        "accounts/login",
    ]
    .iter()
    .any(|k| low.contains(k))
    {
        bail!("{} asks you to log in first. Log in once in Ghost's browser (it remembers you), then post again. {now}", p.name);
    }
    for _ in 0..10 {
        let snap = text_of(hub.run(dir, "browser_snapshot", &json!({})).await?);
        let post_ref = snap.lines().map(str::trim).find(|l| {
            let mut w = l.split_whitespace();
            let (Some(r), Some(role)) = (w.next(), w.next()) else {
                return false;
            };
            r.starts_with('e')
                && role == "button"
                && (l.contains("\"Post\"") || l.contains("\"Post all\""))
                && !l.contains("[disabled]")
        });
        if let Some(line) = post_ref {
            let r = line.split_whitespace().next().unwrap_or_default();
            let done = text_of(
                hub.run(dir, "browser_action", &json!({ "kind": "click", "ref": r }))
                    .await?,
            );
            tokio::time::sleep(Duration::from_secs(3)).await;
            return Ok(Published {
                network: p.name.into(),
                parts: 1,
                url: done.rsplit("Now on: ").next().unwrap_or("").to_owned(),
            });
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
    bail!("{}'s Post button did not appear; open it with browser_snapshot and finish with browser_action", p.name)
}

/// Validate non-empty text and at least one distinct supported destination platform.
pub fn validate_targets(text: &str, ids: &[String]) -> Result<Vec<String>> {
    if text.trim().is_empty() {
        bail!("nothing to post");
    }
    let mut clean = Vec::new();
    for raw in ids {
        let p = platform(raw.trim())?;
        if !clean.iter().any(|existing: &String| existing == p.id) {
            clean.push(p.id.to_owned());
        }
    }
    if clean.is_empty() {
        bail!("specify at least one destination platform");
    }
    Ok(clean)
}

/// Publish now to each network. One failure does not stop the others.
pub async fn publish(
    hub: &crate::ghosttab::Hub,
    dir: &Path,
    text: &str,
    ids: &[String],
) -> Vec<Result<Published>> {
    let clean = match validate_targets(text, ids) {
        Ok(c) => c,
        Err(e) => return vec![Err(e)],
    };
    let mut out = vec![];
    for id in clean {
        let r = async {
            let p = platform(&id)?;
            let text = text.trim();
            if text.is_empty() {
                bail!("nothing to post");
            }
            let parts = if p.threads { split_thread(p, text) } else { vec![text.to_owned()] };
            if !p.threads && count(p, text) > p.max {
                bail!("{} allows {} and this is {}; shorten it (social_check shows the count)", p.name, p.max, count(p, text));
            }
            match (p.id, p.route) {
                ("bluesky", _) => bluesky(dir, &parts).await,
                ("mastodon", _) => mastodon(dir, &parts).await,
                ("telegram", _) => telegram(dir, &parts).await,
                ("discord", _) => discord(dir, &parts).await,
                (_, Route::Intent(prefix)) => via_intent(hub, dir, p, prefix, text).await,
                _ => bail!("{} has no posting API Ghost can use{}; open it with browser_navigate and post with browser_action",
                    p.name, if p.note.is_empty() { String::new() } else { format!(" ({})", p.note) }),
            }
        }
        .await;
        out.push(r);
    }
    out
}

pub fn summary(results: &[Result<Published>], ids: &[String]) -> String {
    results
        .iter()
        .zip(ids)
        .map(|(r, id)| match r {
            Ok(p) => format!(
                "✓ {}{}: {}",
                p.network,
                if p.parts > 1 {
                    format!(" (thread of {})", p.parts)
                } else {
                    String::new()
                },
                p.url
            ),
            Err(e) => format!("✗ {id}: {e:#}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ── Queue slots and scheduling ──────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// "mon".."sun" → local "HH:MM" times.
    pub slots: std::collections::BTreeMap<String, Vec<String>>,
}

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

impl Default for Settings {
    fn default() -> Self {
        Self {
            slots: DAYS
                .iter()
                .map(|d| {
                    (
                        d.to_string(),
                        vec!["09:00".into(), "13:00".into(), "18:00".into()],
                    )
                })
                .collect(),
        }
    }
}

pub fn settings(dir: &Path) -> Settings {
    std::fs::read_to_string(dir.join("social.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_settings(dir: &Path, s: &Settings) -> Result<()> {
    for (day, times) in &s.slots {
        if !DAYS.contains(&day.as_str()) {
            bail!("unknown day {day:?}; use mon, tue, wed, thu, fri, sat, sun");
        }
        for t in times {
            NaiveTime::parse_from_str(t, "%H:%M")
                .with_context(|| format!("{t:?} is not a HH:MM time"))?;
        }
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("social.json"), serde_json::to_string_pretty(s)?)?;
    Ok(())
}

/// Run times (unix ms) already taken by scheduled posts.
fn taken(db: &Db) -> Result<Vec<i64>> {
    db.with(|c| {
        let mut st = c.prepare("SELECT next_run_at FROM tasks WHERE kind = 'post' AND status = 'queued' AND next_run_at IS NOT NULL")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
}

/// The next `n` free queue slots after `now_ms`.
pub fn free_slots(db: &Db, dir: &Path, now_ms: i64, n: usize) -> Result<Vec<i64>> {
    let s = settings(dir);
    let taken = taken(db)?;
    let start = Local
        .timestamp_millis_opt(now_ms)
        .single()
        .context("bad clock")?
        .date_naive();
    let mut out = vec![];
    for day in 0..60 {
        let date = start + chrono::Duration::days(day);
        let key = DAYS[date.weekday().num_days_from_monday() as usize];
        let mut times: Vec<NaiveTime> = s
            .slots
            .get(key)
            .into_iter()
            .flatten()
            .filter_map(|t| NaiveTime::parse_from_str(t, "%H:%M").ok())
            .collect();
        times.sort();
        for t in times {
            let Some(at) = Local.from_local_datetime(&date.and_time(t)).earliest() else {
                continue;
            };
            let ms = at.timestamp_millis();
            if ms > now_ms + 60_000 && !taken.contains(&ms) {
                out.push(ms);
                if out.len() == n {
                    return Ok(out);
                }
            }
        }
    }
    Ok(out)
}

/// "2026-11-25 18:30", "18:30" (today, or tomorrow when past) or RFC 3339.
pub fn parse_time(s: &str, now_ms: i64) -> Result<i64> {
    let s = s.trim();
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(s) {
        return Ok(t.timestamp_millis());
    }
    for f in [
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
        "%d-%m-%Y %H:%M",
        "%d/%m/%Y %H:%M",
    ] {
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(s, f) {
            return Local
                .from_local_datetime(&dt)
                .earliest()
                .map(|d| d.timestamp_millis())
                .context("that local time does not exist");
        }
    }
    let t = NaiveTime::parse_from_str(s, "%H:%M")
        .with_context(|| format!("{s:?}: use YYYY-MM-DD HH:MM or HH:MM"))?;
    let today: NaiveDate = Local
        .timestamp_millis_opt(now_ms)
        .single()
        .context("bad clock")?
        .date_naive();
    let mut at = Local
        .from_local_datetime(&today.and_time(t))
        .earliest()
        .context("that local time does not exist")?
        .timestamp_millis();
    if at <= now_ms {
        at += 86_400_000;
    }
    Ok(at)
}

pub fn local(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format("%a %d %b %Y %H:%M").to_string())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostJob {
    pub text: String,
    pub platforms: Vec<String>,
}

// ── Ideas board ─────────────────────────────────────────────────────────────

pub const STAGES: [&str; 5] = ["idea", "drafting", "ready", "posted", "archived"];

pub fn idea_add(db: &Db, title: &str, body: &str, source: &str) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    let (title, body) = (
        super::shield::redact(title.trim()),
        super::shield::redact(body.trim()),
    );
    db.with(|c| {
        c.execute("INSERT INTO ideas (id, ts, title, body, stage, source) VALUES (?1, ?2, ?3, ?4, 'idea', ?5)", params![id, unix_ms(), title, body, source])?;
        Ok(())
    })?;
    Ok(id)
}

pub fn idea_list(db: &Db, stage: Option<&str>) -> Result<String> {
    let rows: Vec<(String, String, String, String)> = db.with(|c| {
        let mut st = c.prepare("SELECT id, stage, title, body FROM ideas WHERE (?1 IS NULL AND stage != 'archived') OR stage = ?1 ORDER BY ts DESC LIMIT 50")?;
        let rows = st.query_map([stage], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })?;
    if rows.is_empty() {
        return Ok("No ideas yet.".into());
    }
    Ok(rows
        .iter()
        .map(|(id, s, t, b)| {
            format!(
                "{} [{s}] {t}{}",
                &id[..8],
                if b.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", preview(b, 120))
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

pub fn idea_move(db: &Db, id: &str, stage: &str) -> Result<String> {
    if !STAGES.contains(&stage) {
        bail!("stage must be one of {}", STAGES.join(", "));
    }
    let id = id.trim();
    if id.len() < 4 {
        bail!("give at least 4 characters of the idea id");
    }
    let (n, title): (usize, Option<String>) = db.with(|c| {
        let ids: Vec<(String, String)> = {
            let mut st = c.prepare("SELECT id, title FROM ideas WHERE id LIKE ?1")?;
            let rows = st.query_map([format!("{id}%")], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        if let [(full, t)] = ids.as_slice() {
            c.execute(
                "UPDATE ideas SET stage = ?2 WHERE id = ?1",
                params![full, stage],
            )?;
            return Ok((1, Some(t.clone())));
        }
        Ok((ids.len(), None))
    })?;
    match (n, title) {
        (1, Some(t)) => Ok(format!("Moved \"{t}\" to {stage}.")),
        (0, _) => bail!("no idea with id {id:?}"),
        _ => bail!("{n} ideas start with {id:?}; give more characters"),
    }
}

// ── RSS / Atom ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct FeedItem {
    pub id: String,
    pub title: String,
    pub link: String,
    pub summary: String,
    pub date: String,
}

fn tag(block: &str, names: &[&str]) -> String {
    for n in names {
        let re = Regex::new(&format!(r"(?is)<{n}(?:\s[^>]*)?>(.*?)</{n}>")).unwrap();
        if let Some(c) = re.captures(block) {
            let raw = c[1].trim();
            let raw = raw
                .strip_prefix("<![CDATA[")
                .and_then(|r| r.strip_suffix("]]>"))
                .unwrap_or(raw);
            return decode_entities(raw.trim());
        }
    }
    String::new()
}

/// RSS 2.0 `<item>` and Atom `<entry>`, with CDATA, entities and Atom links.
pub fn parse_feed(xml: &str) -> (String, Vec<FeedItem>) {
    let blocks = Regex::new(r"(?is)<(item|entry)(?:\s[^>]*)?>(.*?)</(?:item|entry)>").unwrap();
    let atom_link = Regex::new(r#"(?is)<link\b([^>]*?)/?>"#).unwrap();
    let attr = |s: &str, k: &str| {
        Regex::new(&format!(r#"{k}\s*=\s*["']([^"']*)["']"#))
            .unwrap()
            .captures(s)
            .map(|c| decode_entities(&c[1]))
    };
    let head = blocks.find(xml).map(|m| &xml[..m.start()]).unwrap_or(xml);
    let feed_title = html_to_text(&tag(head, &["title"]));
    let mut items = vec![];
    for c in blocks.captures_iter(xml) {
        let b = &c[2];
        let mut link = tag(b, &["link"]);
        if link.is_empty() || c[1].eq_ignore_ascii_case("entry") {
            let alt = atom_link
                .captures_iter(b)
                .map(|l| l[1].to_owned())
                .find(|a| attr(a, "rel").map_or(true, |r| r == "alternate"));
            if let Some(href) = alt.and_then(|a| attr(&a, "href")) {
                link = href;
            }
        }
        let title = html_to_text(&tag(b, &["title"]));
        let summary = html_to_text(&tag(
            b,
            &["description", "summary", "content", "content:encoded"],
        ));
        let date = tag(b, &["pubDate", "published", "updated", "dc:date"]);
        let id = tag(b, &["guid", "id"]);
        let id = if id.is_empty() {
            if link.is_empty() {
                title.clone()
            } else {
                link.clone()
            }
        } else {
            id
        };
        if !title.is_empty() || !link.is_empty() {
            items.push(FeedItem {
                id,
                title,
                link,
                summary: preview(&summary, 300),
                date,
            });
        }
    }
    (feed_title, items)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FeedWatch {
    pub url: String,
    #[serde(default)]
    pub seen: Vec<String>,
    #[serde(default)]
    pub to_ideas: bool,
    #[serde(default)]
    pub started: bool,
}

/// Peek new items without mutating `w.seen` yet so failed inserts can be retried.
pub fn feed_peek(w: &FeedWatch, xml: &str) -> (String, Vec<FeedItem>, bool) {
    let (title, items) = parse_feed(xml);
    let fresh: Vec<FeedItem> = items
        .iter()
        .filter(|i| {
            !w.seen
                .contains(&sha256_hex(i.id.as_bytes())[..16].to_owned())
        })
        .cloned()
        .collect();
    let first = !w.started;
    (title, if first { items } else { fresh }, first)
}

/// Record only processed feed items as seen (preserving unseen failed items for retry).
pub fn feed_mark_seen(w: &mut FeedWatch, items: &[FeedItem]) {
    for i in items {
        let h = sha256_hex(i.id.as_bytes())[..16].to_owned();
        if !w.seen.contains(&h) {
            w.seen.push(h);
        }
    }
    let excess = w.seen.len().saturating_sub(500);
    w.seen.drain(..excess);
    w.started = true;
}

/// New items since the last check (the first check only records what is there).
#[cfg(test)]
pub fn feed_news(w: &mut FeedWatch, xml: &str) -> (String, Vec<FeedItem>) {
    let (title, items, first) = feed_peek(w, xml);
    feed_mark_seen(w, &items);
    (title, if first { vec![] } else { items })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_like_each_network() {
        let x = platform("twitter").unwrap();
        assert_eq!(
            count(
                x,
                "hello https://example.com/a/very/long/path/that/is/long."
            ),
            6 + 23 + 1
        );
        assert_eq!(count(x, "नमस्ते"), 6, "Devanagari in twitter-text v3 has length 6 (6 code points in light range, or 3 graphemes x 2)");
        assert_eq!(
            count(platform("bluesky").unwrap(), "नमस्ते 👋🏽"),
            5,
            "graphemes: न म स्ते space 👋🏽"
        );
        assert_eq!(
            count(platform("mastodon").unwrap(), "see https://a.co"),
            4 + 23
        );
        assert!(platform("myspace").is_err());
        let report = check(
            &"word ".repeat(80),
            &["bluesky".into(), "x".into(), "linkedin".into()],
        )
        .unwrap();
        assert!(
            report.contains("thread of")
                && report.contains("over the limit")
                && report.contains("LinkedIn: 399/3000"),
            "{report}"
        );
    }

    #[test]
    fn threads_fit_and_number() {
        let p = platform("bluesky").unwrap();
        let text = "This is a sentence about Rust. ".repeat(30);
        let parts = split_thread(p, &text);
        assert!(parts.len() >= 3);
        assert!(parts.iter().all(|t| count(p, t) <= p.max), "{parts:?}");
        assert!(parts[0].ends_with(&format!("1/{}", parts.len())));
        assert_eq!(split_thread(p, "short"), vec!["short"]);
    }

    #[test]
    fn parses_rss_and_atom() {
        let rss = r#"<rss><channel><title>Blog &amp; News</title><item><title><![CDATA[First <b>post</b>]]></title><link>https://b.example/1</link>
            <guid>g1</guid><description>&lt;p&gt;Hello&lt;/p&gt;</description><pubDate>Mon, 23 Nov 2026 10:00:00 GMT</pubDate></item></channel></rss>"#;
        let (t, items) = parse_feed(rss);
        assert_eq!(t, "Blog & News");
        assert_eq!(
            items[0],
            FeedItem {
                id: "g1".into(),
                title: "First post".into(),
                link: "https://b.example/1".into(),
                summary: "Hello".into(),
                date: "Mon, 23 Nov 2026 10:00:00 GMT".into()
            }
        );
        let atom = r#"<feed><title>A</title><entry><title>E1</title><link rel="alternate" href="https://a.example/e1"/><id>tag:1</id><updated>2026-11-23</updated><summary>S</summary></entry></feed>"#;
        let (_, items) = parse_feed(atom);
        assert_eq!(
            (items[0].link.as_str(), items[0].id.as_str()),
            ("https://a.example/e1", "tag:1")
        );
        let mut w = FeedWatch {
            url: "u".into(),
            ..Default::default()
        };
        assert!(
            feed_news(&mut w, rss).1.is_empty(),
            "first check only records"
        );
        let more = rss.replace(
            "<item>",
            "<item><title>New</title><link>https://b.example/2</link><guid>g2</guid></item><item>",
        );
        let (_, fresh) = feed_news(&mut w, &more);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].title, "New");
    }

    #[test]
    fn slots_skip_taken_and_past() {
        let db = Db::in_memory().unwrap();
        let dir = std::env::temp_dir().join(format!("ghost-social-{}", uuid::Uuid::new_v4()));
        let mut s = Settings::default();
        s.slots = DAYS
            .iter()
            .map(|d| (d.to_string(), vec!["10:00".into()]))
            .collect();
        save_settings(&dir, &s).unwrap();
        let now = parse_time("2026-11-24 09:00", 0).unwrap();
        let slots = free_slots(&db, &dir, now, 2).unwrap();
        assert_eq!(local(slots[0]), "Tue 24 Nov 2026 10:00");
        let t = super::super::tasks::create_at(&db, "post", "p", "", None, "{}", Some(slots[0]))
            .unwrap();
        assert_eq!(t.next_run_at, Some(slots[0]));
        assert_eq!(
            local(free_slots(&db, &dir, now, 1).unwrap()[0]),
            "Wed 25 Nov 2026 10:00",
            "taken slot skipped"
        );
        assert!(save_settings(
            &dir,
            &Settings {
                slots: [("funday".to_string(), vec![])].into_iter().collect()
            }
        )
        .is_err());
        assert_eq!(parse_time("09:30", now).unwrap(), now + 30 * 60_000);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn validate_targets_and_feed_peek_defer_seen() {
        assert!(validate_targets("   ", &["bluesky".into()]).is_err());
        assert!(validate_targets("hello", &[]).is_err());
        assert!(validate_targets("hello", &["nonexistent".into()]).is_err());
        assert_eq!(
            validate_targets("hello", &["bluesky".into(), "BLUESKY".into()]).unwrap(),
            vec!["bluesky".to_owned()]
        );

        let mut w = FeedWatch {
            url: "u".into(),
            started: true,
            ..Default::default()
        };
        let rss = r#"<rss><channel><title>T</title><item><title>A</title><link>https://a</link><guid>g1</guid></item><item><title>B</title><link>https://b</link><guid>g2</guid></item></channel></rss>"#;
        let (_, items, first) = feed_peek(&w, rss);
        assert!(!first);
        assert_eq!(items.len(), 2);
        // Simulate only the first item succeeding; the failed item remains pending.
        feed_mark_seen(&mut w, &items[..1]);
        let (_, retry_items, _) = feed_peek(&w, rss);
        assert_eq!(retry_items.len(), 1);
        assert_eq!(retry_items[0].title, "B");
    }
}
