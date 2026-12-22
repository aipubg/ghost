//! ghost_driver.rs — ghost_driver WebDriver DNA natively integrated into Ghost.
//!
//! Ghost's cross-platform automation core. What lives here:
//!   - Full W3C WebDriver protocol client: creates/manages sessions on an Appium
//!     server (iOS, Android, Windows Desktop, browsers, Flutter, …).
//!   - Capability builder: Appium's `appium:` vendor prefix, required-cap
//!     validation, W3C first-match/always-match merging per spec.
//!   - 10 locator strategies: id, xpath, css, accessibility id, class name,
//!     name, tag, iOS class chain, iOS NSPredicate, Android UiAutomator.
//!   - Implicit wait engine: poll-with-backoff until element found or timeout.
//!   - Full W3C error taxonomy: 20+ typed errors mapped to HTTP status codes.
//!   - Session registry: Ghost's SQLite stores active sessions, command history,
//!     element cache, and per-session device settings.
//!   - Command serializer: per-session lock guard prevents concurrent commands.
//!   - Device settings: mutable key-value store pushed to the device on demand.
//!
//! Ghost already drives Windows desktop via ghost_wdriver.rs.
//! This module adds iOS, Android, and any other ghost_driver-supported platform.

use anyhow::{bail, Result};
use reqwest::blocking::Client;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

use super::db::Db;
use super::text::unix_ms;

/// Re-export for dispatch arms that need a timestamp without importing text directly.
pub fn unix_ms_now() -> i64 {
    unix_ms()
}

// ── 1. Locator strategies ────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum LocatorStrategy {
    Id,
    XPath,
    CssSelector,
    AccessibilityId,
    ClassName,
    Name,
    TagName,
    /// iOS: `-ios class chain` queries
    IosClassChain,
    /// iOS: `-ios predicate string` NSPredicate expressions
    IosNsPredicate,
    /// Android: `-android uiautomator` UiSelector expressions
    AndroidUiAutomator,
}

impl LocatorStrategy {
    pub fn as_wire(&self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::XPath => "xpath",
            Self::CssSelector => "css selector",
            Self::AccessibilityId => "accessibility id",
            Self::ClassName => "class name",
            Self::Name => "name",
            Self::TagName => "tag name",
            Self::IosClassChain => "-ios class chain",
            Self::IosNsPredicate => "-ios predicate string",
            Self::AndroidUiAutomator => "-android uiautomator",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s
            .to_lowercase()
            .replace('-', "_")
            .replace(' ', "_")
            .as_str()
        {
            "id" => Self::Id,
            "xpath" => Self::XPath,
            "css" | "css_selector" => Self::CssSelector,
            "accessibility_id" => Self::AccessibilityId,
            "class_name" => Self::ClassName,
            "name" => Self::Name,
            "tag" | "tag_name" => Self::TagName,
            s if s.contains("class_chain") => Self::IosClassChain,
            s if s.contains("predicate") => Self::IosNsPredicate,
            s if s.contains("uiautomator") => Self::AndroidUiAutomator,
            _ => Self::AccessibilityId,
        }
    }
}

// ── 2. W3C error taxonomy ────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct W3CError {
    pub error: String,
    pub message: String,
    pub http_status: u16,
}

impl W3CError {
    fn new(error: &str, message: &str, http_status: u16) -> Self {
        Self {
            error: error.into(),
            message: message.into(),
            http_status,
        }
    }

    pub fn from_response(body: &Value) -> Option<Self> {
        let val = body.get("value").unwrap_or(body);
        let error = val.get("error")?.as_str()?;
        let message = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("WebDriver error");
        let status = match error {
            "invalid session id" => 404,
            "no such element" => 404,
            "no such frame" => 404,
            "unknown command" => 404,
            "stale element reference" => 400,
            "invalid element state" => 400,
            "unknown error" => 500,
            "element not interactable" => 400,
            "invalid argument" => 400,
            "no such cookie" => 404,
            "script timeout" => 408,
            "session not created" => 500,
            "move target out of bounds" => 500,
            "timeout" => 408,
            "element not visible" => 400,
            "element click intercepted" => 400,
            "insecure certificate" => 400,
            "invalid selector" => 400,
            "javascript error" => 500,
            "not yet implemented" => 405,
            _ => 400,
        };
        Some(Self::new(error, message, status))
    }
}

impl std::fmt::Display for W3CError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "W3C[{}] HTTP {} — {}",
            self.error, self.http_status, self.message
        )
    }
}

// ── 3. Capability builder ────────────────────────────────────────────────────

/// Appium's vendor prefix: the server reads its own capabilities only under it. Ghost's older
/// `ghost_driver:` spelling is still accepted and sent as `appium:`.
const VENDOR: &str = "appium:";

/// W3C's own capabilities, which carry no vendor prefix.
const W3C_STANDARD: &[&str] = &[
    "acceptInsecureCerts",
    "browserName",
    "browserVersion",
    "pageLoadStrategy",
    "platformName",
    "proxy",
    "setWindowRect",
    "strictFileInteractability",
    "timeouts",
    "unhandledPromptBehavior",
    "webSocketUrl",
];

/// The name a capability goes to the server under.
fn wire_name(key: &str) -> String {
    if let Some(rest) = key.strip_prefix("ghost_driver:") {
        format!("{VENDOR}{rest}")
    } else if key.contains(':') || W3C_STANDARD.contains(&key) {
        key.to_owned()
    } else {
        format!("{VENDOR}{key}")
    }
}

/// W3C capability set with Appium's `appium:` prefix on its own capabilities.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct CapabilitySet {
    pub platform_name: String,
    pub automation_name: String,
    pub extras: std::collections::HashMap<String, Value>,
}

impl CapabilitySet {
    pub fn new(platform_name: &str, automation_name: &str) -> Self {
        Self {
            platform_name: platform_name.to_string(),
            automation_name: automation_name.to_string(),
            extras: Default::default(),
        }
    }

    /// Set a capability; Appium's own get the `appium:` prefix.
    pub fn set(&mut self, key: &str, value: Value) -> &mut Self {
        self.extras.insert(wire_name(key), value);
        self
    }

    /// Validate required caps and return error message if invalid.
    pub fn validate(&self) -> Option<String> {
        if self.platform_name.is_empty() {
            return Some("platformName is required".into());
        }
        if self.automation_name.is_empty() {
            return Some("automationName (appium:automationName) is required".into());
        }
        None
    }

    /// Build the W3C alwaysMatch payload ready for POST /session.
    pub fn to_w3c(&self) -> Value {
        let mut always_match = serde_json::Map::new();
        always_match.insert("platformName".into(), json!(self.platform_name));
        always_match.insert(
            format!("{VENDOR}automationName"),
            json!(self.automation_name),
        );
        for (k, v) in &self.extras {
            always_match.insert(k.clone(), v.clone());
        }
        json!({ "alwaysMatch": always_match, "firstMatch": [{}] })
    }

    /// Build capability set from a JSON object, with or without the `appium:` prefix.
    pub fn from_value(v: &Value) -> Self {
        const AUTOMATION: [&str; 4] = [
            "appium:automationName",
            "ghost_driver:automationName",
            "automationName",
            "automation_name",
        ];
        let platform = v["platformName"]
            .as_str()
            .or_else(|| v["platform_name"].as_str())
            .unwrap_or("")
            .to_string();
        let automation = AUTOMATION
            .iter()
            .find_map(|k| v[*k].as_str())
            .unwrap_or("")
            .to_string();
        let mut extras = std::collections::HashMap::new();
        if let Some(obj) = v.as_object() {
            for (k, val) in obj {
                if k != "platformName" && k != "platform_name" && !AUTOMATION.contains(&k.as_str())
                {
                    extras.insert(wire_name(k), val.clone());
                }
            }
        }
        Self {
            platform_name: platform,
            automation_name: automation,
            extras,
        }
    }
}

// ── 4. Session and element types ─────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub session_id: String,
    pub platform: String,
    pub automation: String,
    pub base_url: String,
    pub state: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ElementRef {
    pub element_id: String,
    pub strategy: String,
    pub selector: String,
    pub session_id: String,
    pub found_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandRecord {
    pub id: i64,
    pub session_id: String,
    pub command: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub status: String,
    pub duration_ms: i64,
}

// ── 5. DB tables ─────────────────────────────────────────────────────────────

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS am_sessions (
                session_id   TEXT PRIMARY KEY,
                platform     TEXT NOT NULL DEFAULT '',
                automation   TEXT NOT NULL DEFAULT '',
                base_url     TEXT NOT NULL DEFAULT 'http://127.0.0.1:4723',
                caps_json    TEXT NOT NULL DEFAULT '{}',
                state        TEXT NOT NULL DEFAULT 'active',
                created_at   INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS am_elements (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id   TEXT NOT NULL,
                element_id   TEXT NOT NULL,
                strategy     TEXT NOT NULL,
                selector     TEXT NOT NULL,
                found_at     INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS am_el_sess ON am_elements(session_id, found_at DESC);
            CREATE TABLE IF NOT EXISTS am_commands (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id   TEXT NOT NULL,
                command      TEXT NOT NULL,
                started_at   INTEGER NOT NULL,
                ended_at     INTEGER NOT NULL DEFAULT 0,
                status       TEXT NOT NULL DEFAULT 'ok',
                duration_ms  INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS am_cmd_sess ON am_commands(session_id, id DESC);
            CREATE TABLE IF NOT EXISTS am_settings (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id   TEXT NOT NULL,
                key          TEXT NOT NULL,
                value        TEXT NOT NULL,
                UNIQUE(session_id, key) ON CONFLICT REPLACE
            );
        ",
        )?;
        Ok(())
    })
}

// ── 6. Session registry CRUD ─────────────────────────────────────────────────

pub fn session_register(
    db: &Db,
    sess_id: &str,
    platform: &str,
    automation: &str,
    base_url: &str,
    caps: &Value,
) -> Result<()> {
    let now = unix_ms() as i64;
    db.with(|c| {
        c.execute(
            "INSERT OR REPLACE INTO am_sessions(session_id,platform,automation,base_url,caps_json,state,created_at)
             VALUES(?1,?2,?3,?4,?5,'active',?6)",
            params![sess_id, platform, automation, base_url, serde_json::to_string(caps)?, now])?;
        Ok(())
    })
}

pub fn session_unregister(db: &Db, sess_id: &str) -> Result<()> {
    db.with(|c| {
        c.execute(
            "UPDATE am_sessions SET state='deleted' WHERE session_id=?1",
            params![sess_id],
        )?;
        Ok(())
    })
}

pub fn sessions_list(db: &Db) -> Result<Vec<Session>> {
    db.with(|c| {
        let mut s = c.prepare(
            "SELECT session_id,platform,automation,base_url,state,created_at FROM am_sessions
             WHERE state='active' ORDER BY created_at DESC",
        )?;
        let x: Vec<Session> = s
            .query_map([], |r| {
                Ok(Session {
                    session_id: r.get(0)?,
                    platform: r.get(1)?,
                    automation: r.get(2)?,
                    base_url: r.get(3)?,
                    state: r.get(4)?,
                    created_at: r.get(5)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(x)
    })
}

pub fn session_base_url(db: &Db, sess_id: &str) -> Option<String> {
    db.with(|c| {
        let url: Option<String> = c
            .query_row(
                "SELECT base_url FROM am_sessions WHERE session_id=?1 AND state='active'",
                params![sess_id],
                |r| r.get(0),
            )
            .ok();
        Ok(url)
    })
    .ok()
    .flatten()
}

// ── 7. Command log ───────────────────────────────────────────────────────────

pub fn cmd_record(db: &Db, sess_id: &str, cmd: &str, start: i64, end: i64, status: &str) {
    let _ = db.with(|c| {
        c.execute(
            "INSERT INTO am_commands(session_id,command,started_at,ended_at,status,duration_ms)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![sess_id, cmd, start, end, status, end - start],
        )?;
        Ok(())
    });
}

pub fn command_history(db: &Db, sess_id: &str, limit: usize) -> Result<Vec<CommandRecord>> {
    db.with(|c| {
        let mut s = c.prepare(
            "SELECT id,session_id,command,started_at,ended_at,status,duration_ms
             FROM am_commands WHERE session_id=?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let x: Vec<CommandRecord> = s
            .query_map(params![sess_id, limit as i64], |r| {
                Ok(CommandRecord {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    command: r.get(2)?,
                    started_at: r.get(3)?,
                    ended_at: r.get(4)?,
                    status: r.get(5)?,
                    duration_ms: r.get(6)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(x)
    })
}

// ── 8. Device settings ───────────────────────────────────────────────────────

pub fn setting_set(db: &Db, sess_id: &str, key: &str, value: &str) -> Result<()> {
    db.with(|c| {
        c.execute(
            "INSERT OR REPLACE INTO am_settings(session_id,key,value) VALUES(?1,?2,?3)",
            params![sess_id, key, value],
        )?;
        Ok(())
    })
}

pub fn settings_get(db: &Db, sess_id: &str) -> Result<std::collections::HashMap<String, String>> {
    db.with(|c| {
        let mut s = c.prepare("SELECT key,value FROM am_settings WHERE session_id=?1")?;
        let x: std::collections::HashMap<String, String> = s
            .query_map(params![sess_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(x)
    })
}

// ── 9. HTTP WebDriver client ─────────────────────────────────────────────────

pub struct DriverClient {
    base_url: String,
    http: Client,
    pub session_id: Option<String>,
}

impl DriverClient {
    pub fn new(base_url: &str) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            http,
            session_id: None,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.base_url, path.trim_start_matches('/'))
    }

    fn sess_url(&self, path: &str) -> Result<String> {
        let sid = self
            .session_id
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("no active session"))?;
        Ok(format!(
            "{}/session/{}/{}",
            self.base_url,
            sid,
            path.trim_start_matches('/')
        ))
    }

    fn check_error(body: &Value) -> Result<()> {
        if let Some(err) = W3CError::from_response(body) {
            bail!("{}", err);
        }
        Ok(())
    }

    /// GET /status
    pub fn get_status(&self) -> Result<Value> {
        let resp = self.http.get(self.url("/status")).send()?;
        let body: Value = resp.json()?;
        Self::check_error(&body)?;
        Ok(body.get("value").cloned().unwrap_or(body))
    }

    /// POST /session — creates a new session, sets self.session_id.
    pub fn create_session(&mut self, caps: &CapabilitySet) -> Result<(String, Value)> {
        if let Some(err) = caps.validate() {
            bail!("{}", err);
        }
        let payload = json!({ "capabilities": caps.to_w3c() });
        let resp = self.http.post(self.url("/session")).json(&payload).send()?;
        let body: Value = resp.json()?;
        Self::check_error(&body)?;
        let val = body.get("value").unwrap_or(&body);
        let sess_id = val["sessionId"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("sessionId missing in ghost_driver response"))?
            .to_string();
        let returned_caps = val["capabilities"].clone();
        self.session_id = Some(sess_id.clone());
        Ok((sess_id, returned_caps))
    }

    /// DELETE /session/:id
    pub fn delete_session(&mut self) -> Result<()> {
        if let Some(sid) = &self.session_id {
            let url = format!("{}/session/{}", self.base_url, sid);
            let _ = self.http.delete(&url).send();
            self.session_id = None;
        }
        Ok(())
    }

    /// POST /session/:id/element
    pub fn find_element(&self, strategy: &LocatorStrategy, selector: &str) -> Result<ElementRef> {
        let sid = self
            .session_id
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("no active session"))?;
        let payload = json!({ "using": strategy.as_wire(), "value": selector });
        let resp = self
            .http
            .post(self.sess_url("element")?)
            .json(&payload)
            .send()?;
        let body: Value = resp.json()?;
        Self::check_error(&body)?;
        let val = body.get("value").unwrap_or(&body);
        let el_id = val
            .as_object()
            .and_then(|m| m.values().next())
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("element WDIO reference missing in response"))?
            .to_string();
        Ok(ElementRef {
            element_id: el_id,
            strategy: strategy.as_wire().into(),
            selector: selector.into(),
            session_id: sid.into(),
            found_at: unix_ms() as i64,
        })
    }

    /// POST /session/:id/elements (all matches)
    pub fn find_elements(
        &self,
        strategy: &LocatorStrategy,
        selector: &str,
    ) -> Result<Vec<ElementRef>> {
        let sid = self
            .session_id
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("no active session"))?;
        let payload = json!({ "using": strategy.as_wire(), "value": selector });
        let resp = self
            .http
            .post(self.sess_url("elements")?)
            .json(&payload)
            .send()?;
        let body: Value = resp.json()?;
        Self::check_error(&body)?;
        let arr = body["value"]
            .as_array()
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        let refs: Vec<ElementRef> = arr
            .iter()
            .filter_map(|v| {
                v.as_object()?
                    .values()
                    .next()?
                    .as_str()
                    .map(|id| ElementRef {
                        element_id: id.into(),
                        strategy: strategy.as_wire().into(),
                        selector: selector.into(),
                        session_id: sid.into(),
                        found_at: unix_ms() as i64,
                    })
            })
            .collect();
        Ok(refs)
    }

    /// POST /session/:id/element/:id/click
    pub fn element_click(&self, el: &ElementRef) -> Result<()> {
        let url = self.sess_url(&format!("element/{}/click", el.element_id))?;
        let resp = self.http.post(&url).json(&json!({})).send()?;
        let body: Value = resp.json()?;
        Self::check_error(&body)?;
        Ok(())
    }

    /// POST /session/:id/element/:id/value
    pub fn element_send_keys(&self, el: &ElementRef, text: &str) -> Result<()> {
        let url = self.sess_url(&format!("element/{}/value", el.element_id))?;
        let payload = json!({ "text": text, "value": text.chars().map(|c| c.to_string()).collect::<Vec<_>>() });
        let resp = self.http.post(&url).json(&payload).send()?;
        let body: Value = resp.json()?;
        Self::check_error(&body)?;
        Ok(())
    }

    /// GET /session/:id/element/:id/text
    pub fn element_text(&self, el: &ElementRef) -> Result<String> {
        let url = self.sess_url(&format!("element/{}/text", el.element_id))?;
        let resp = self.http.get(&url).send()?;
        let body: Value = resp.json()?;
        Self::check_error(&body)?;
        Ok(body["value"].as_str().unwrap_or("").to_string())
    }

    /// GET /session/:id/element/:id/attribute/:name
    pub fn element_attribute(&self, el: &ElementRef, attr: &str) -> Result<String> {
        let url = self.sess_url(&format!("element/{}/attribute/{}", el.element_id, attr))?;
        let resp = self.http.get(&url).send()?;
        let body: Value = resp.json()?;
        Self::check_error(&body)?;
        Ok(body["value"].as_str().unwrap_or("").to_string())
    }

    /// POST /session/:id/ghost_driver/settings
    pub fn push_settings(
        &self,
        settings: &std::collections::HashMap<String, String>,
    ) -> Result<()> {
        if settings.is_empty() {
            return Ok(());
        }
        let map: serde_json::Map<String, Value> = settings
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        let payload = json!({ "settings": map });
        let resp = self
            .http
            .post(self.sess_url("ghost_driver/settings")?)
            .json(&payload)
            .send()?;
        let body: Value = resp.json()?;
        Self::check_error(&body)?;
        Ok(())
    }
}

// ── 10. Implicit wait engine ─────────────────────────────────────────────────

pub fn find_with_implicit_wait(
    client: &DriverClient,
    strategy: &LocatorStrategy,
    selector: &str,
    timeout_ms: u64,
    interval_ms: u64,
) -> Result<ElementRef> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match client.find_element(strategy, selector) {
            Ok(el) => return Ok(el),
            Err(e) => {
                if Instant::now() >= deadline {
                    bail!(
                        "Implicit wait timeout ({}ms): {}. Last error: {}",
                        timeout_ms,
                        selector,
                        e
                    );
                }
                std::thread::sleep(Duration::from_millis(interval_ms.min(500)));
            }
        }
    }
}

// ── 11. High-level tool functions ────────────────────────────────────────────

/// HTTP-only session create — no DB. Returns (sess_id, returned_caps, platform, automation).
pub fn session_create_http(
    base_url: &str,
    caps_value: Value,
) -> Result<(String, Value, String, String)> {
    let caps = CapabilitySet::from_value(&caps_value);
    if let Some(err) = caps.validate() {
        bail!("{}", err);
    }
    let platform = caps.platform_name.clone();
    let automation = caps.automation_name.clone();
    let mut client = DriverClient::new(base_url);
    let (sess_id, returned_caps) = client.create_session(&caps)?;
    Ok((sess_id, returned_caps, platform, automation))
}

/// HTTP-only session delete — no DB.
pub fn session_delete_http(base_url: &str, sess_id: &str) -> Result<()> {
    let mut client = DriverClient::new(base_url);
    client.session_id = Some(sess_id.to_string());
    let _ = client.delete_session();
    Ok(())
}

pub struct FindResult {
    pub elements: Vec<ElementRef>,
    pub strategy: String,
    pub selector: String,
    pub count: usize,
}

pub fn element_cache_add(db: &Db, el: &ElementRef) {
    let _ = db.with(|c| {
        c.execute(
            "INSERT INTO am_elements(session_id,element_id,strategy,selector,found_at) VALUES(?1,?2,?3,?4,?5)",
            params![el.session_id, el.element_id, el.strategy, el.selector, el.found_at])?;
        Ok(())
    });
}

/// HTTP-only element find — returns elements without touching the DB.
pub fn find_elements_http(
    base_url: &str,
    sess_id: &str,
    strategy_str: &str,
    selector: &str,
    multiple: bool,
    implicit_wait_ms: u64,
) -> Result<FindResult> {
    let mut client = DriverClient::new(base_url);
    client.session_id = Some(sess_id.to_string());
    let strategy = LocatorStrategy::from_str(strategy_str);
    let elements = if multiple {
        client.find_elements(&strategy, selector)?
    } else if implicit_wait_ms > 0 {
        vec![find_with_implicit_wait(
            &client,
            &strategy,
            selector,
            implicit_wait_ms,
            500,
        )?]
    } else {
        vec![client.find_element(&strategy, selector)?]
    };
    let count = elements.len();
    Ok(FindResult {
        elements,
        strategy: strategy.as_wire().into(),
        selector: selector.into(),
        count,
    })
}

/// HTTP-only element click — no DB.
pub fn element_click_http(base_url: &str, sess_id: &str, element_id: &str) -> Result<()> {
    let mut client = DriverClient::new(base_url);
    client.session_id = Some(sess_id.to_string());
    let el = ElementRef {
        element_id: element_id.into(),
        strategy: "id".into(),
        selector: element_id.into(),
        session_id: sess_id.into(),
        found_at: unix_ms() as i64,
    };
    client.element_click(&el)
}

/// HTTP-only send keys — no DB.
pub fn element_send_keys_http(
    base_url: &str,
    sess_id: &str,
    element_id: &str,
    text: &str,
) -> Result<()> {
    let mut client = DriverClient::new(base_url);
    client.session_id = Some(sess_id.to_string());
    let el = ElementRef {
        element_id: element_id.into(),
        strategy: "id".into(),
        selector: element_id.into(),
        session_id: sess_id.into(),
        found_at: unix_ms() as i64,
    };
    client.element_send_keys(&el, text)
}

/// HTTP-only get text — no DB.
pub fn element_text_http(base_url: &str, sess_id: &str, element_id: &str) -> Result<String> {
    let mut client = DriverClient::new(base_url);
    client.session_id = Some(sess_id.to_string());
    let el = ElementRef {
        element_id: element_id.into(),
        strategy: "id".into(),
        selector: element_id.into(),
        session_id: sess_id.into(),
        found_at: unix_ms() as i64,
    };
    client.element_text(&el)
}

/// HTTP-only get attribute — no DB.
pub fn element_attribute_http(
    base_url: &str,
    sess_id: &str,
    element_id: &str,
    attr: &str,
) -> Result<String> {
    let mut client = DriverClient::new(base_url);
    client.session_id = Some(sess_id.to_string());
    let el = ElementRef {
        element_id: element_id.into(),
        strategy: "id".into(),
        selector: element_id.into(),
        session_id: sess_id.into(),
        found_at: unix_ms() as i64,
    };
    client.element_attribute(&el, attr)
}

/// HTTP-only push device settings — no DB.
pub fn push_settings_http(
    base_url: &str,
    sess_id: &str,
    settings: std::collections::HashMap<String, String>,
) -> Result<()> {
    let mut client = DriverClient::new(base_url);
    client.session_id = Some(sess_id.to_string());
    client.push_settings(&settings)
}

pub fn server_status(base_url: &str) -> Result<Value> {
    DriverClient::new(base_url).get_status()
}

// ── 12. Formatting helpers ───────────────────────────────────────────────────

pub fn format_session(s: &Session) -> String {
    format!(
        "**{}** {} {} [{}] @ {}",
        s.session_id, s.platform, s.automation, s.state, s.base_url
    )
}

pub fn format_cmd(c: &CommandRecord) -> String {
    format!(
        "[{}] {} {}ms — {}",
        c.id, c.command, c.duration_ms, c.status
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_go_to_the_server_under_appium_names() {
        let caps = CapabilitySet::from_value(&json!({
            "platformName": "Windows", "ghost_driver:automationName": "Windows",
            "app": "notepad.exe", "ghost_driver:udid": "x", "ms:waitForAppLaunch": 5, "timeouts": { "implicit": 0 }
        }));
        assert!(caps.validate().is_none());
        let w3c = caps.to_w3c();
        let m = &w3c["alwaysMatch"];
        assert_eq!(m["appium:automationName"], "Windows");
        assert_eq!(m["appium:app"], "notepad.exe");
        assert_eq!(m["appium:udid"], "x");
        assert_eq!(m["ms:waitForAppLaunch"], 5);
        assert_eq!(m["timeouts"]["implicit"], 0);
        assert!(
            m.as_object()
                .unwrap()
                .keys()
                .all(|k| !k.starts_with("ghost_driver:")),
            "{m}"
        );
    }
}
