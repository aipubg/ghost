//! Model providers: what Ghost and a model say to each other, which provider is used, how a
//! request is sent, Anthropic's client, and a scripted provider for tests. Services that
//! speak OpenAI's format are in `openai`.
//!
//! Anthropic notes: there is no official Rust SDK, so this speaks the Messages
//! API over HTTP with `anthropic-version: 2026-10-21`. Assistant content is
//! echoed back unchanged (thinking blocks must round-trip), every tool result
//! of a turn goes back in a single user message, and no sampling parameters
//! are sent (they are rejected on that API version).

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::gateway::{self, Gateway, GatewayProvider, Kind};
use crate::config::Config;

// ── Conversation types ───────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub media_type: String,
    pub data_b64: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text(String),
    Image(Image),
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        id: String,
        text: String,
        image: Option<Image>,
        is_error: bool,
    },
}

#[derive(Debug, Clone)]
pub struct Msg {
    pub role: Role,
    pub blocks: Vec<Block>,
    /// What the service sent with a reply besides its words and calls, such as sealed
    /// thinking, and where it came `from`. Only that service and model get it back.
    pub raw: Option<Value>,
}

impl Msg {
    pub fn user_text(s: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            blocks: vec![Block::Text(s.into())],
            raw: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effort {
    Low,
    Medium,
    High,
}

impl Effort {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }
    pub fn from_routing(routing: &str) -> Self {
        match routing {
            "cheapest" => Self::Low,
            "capable" => Self::High,
            _ => Self::Medium,
        }
    }
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

pub struct Request<'a> {
    pub system: &'a str,
    pub messages: &'a [Msg],
    pub tools: &'a [ToolSpec],
    pub max_tokens: u32,
    pub effort: Effort,
    /// Use the "agent" model setting instead of the quick-answer model.
    pub agent_model: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    EndTurn,
    ToolUse,
    MaxTokens,
    Refusal(String),
    Other(String),
}

#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
}

#[derive(Debug, Clone)]
pub struct Response {
    pub blocks: Vec<Block>,
    pub raw: Option<Value>,
    pub stop: Stop,
    pub usage: Usage,
    pub model: String,
    /// Id of the provider that answered: with failover, not always the one that was asked.
    pub provider: String,
}

impl Response {
    pub fn text(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|b| {
                if let Block::Text(t) = b {
                    Some(t.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn tool_uses(&self) -> Vec<(String, String, Value)> {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                Block::ToolUse { id, name, input } => {
                    Some((id.clone(), name.clone(), input.clone()))
                }
                _ => None,
            })
            .collect()
    }
    pub fn as_msg(&self) -> Msg {
        Msg {
            role: Role::Assistant,
            blocks: self.blocks.clone(),
            raw: self.raw.clone(),
        }
    }
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn name(&self) -> &str;
    /// The model that answers; empty when there is none to name.
    fn model(&self) -> String {
        String::new()
    }
    /// Whether the model gets to see pictures.
    fn sees_images(&self) -> bool {
        true
    }
    async fn complete(&self, req: &Request<'_>) -> Result<Response>;
    async fn stream_complete(
        &self,
        req: &Request<'_>,
        on_delta: &(dyn for<'d> Fn(&'d str) + Send + Sync),
    ) -> Result<Response> {
        let r = self.complete(req).await?;
        let t = r.text();
        if !t.is_empty() {
            on_delta(&t);
        }
        Ok(r)
    }
}

// ── Selection ────────────────────────────────────────────────────────────────

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// The provider chosen on the Model gateway page; else the one GHOST_PROVIDER names; else the
/// first one with a key. GHOST_MODEL names another model of it, or as `provider:model` both.
/// Errors explain how to set one up.
pub fn select(cfg: &Config) -> Result<Arc<dyn Provider>> {
    let dir = Config::dir();
    let gw = Gateway::load(&dir).unwrap_or_else(|e| {
        tracing::warn!("gateway: {e:#}");
        Gateway {
            providers: gateway::presets(),
            ..Default::default()
        }
    });
    let forced = env("GHOST_MODEL").map(|m| m.trim().to_owned());
    if let Some((p, model)) = forced.as_deref().and_then(|m| gw.split_name(m)) {
        return from_gateway(p, model);
    }
    if let Some(p) = gw.find(&gw.active) {
        return from_gateway(p, &forced.unwrap_or_else(|| gw.model_for(p)));
    }
    let mut p = match env("GHOST_PROVIDER") {
        Some(id) => {
            let known = || gw.providers.iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(", ");
            let id = match id.trim().to_lowercase().as_str() {
                "claude" => "anthropic".to_owned(),
                "nim" => "nvidia".to_owned(),
                other => other.to_owned(),
            };
            gw.find(&id).with_context(|| format!("unknown GHOST_PROVIDER {id:?}; known: {}", known()))?
        }
        None => ["anthropic", "nvidia", "openai"]
            .iter()
            .filter_map(|id| gw.find(id))
            .chain(&gw.providers)
            .find(|p| p.needs_key && gateway::ready(&dir, p))
            .or_else(|| gw.providers.iter().find(|p| !p.needs_key && gateway::running(p)))
            .context("No AI provider is set up. Add a key on the Model gateway page, or save one with `ghost.exe --set-key gemini` (or nvidia, openai, anthropic…).")?,
    }
    .clone();
    // Each can be pointed elsewhere the way other tools do it: OPENAI_BASE_URL, NVIDIA_MODEL…
    let prefix = p
        .key_env
        .strip_suffix("_API_KEY")
        .unwrap_or_default()
        .to_owned();
    let set = |what: &str| {
        if prefix.is_empty() {
            None
        } else {
            env(&format!("{prefix}_{what}"))
        }
    };
    if let Some(base) = set("BASE_URL") {
        p.base_url = with_path_of(&base, &p.base_url);
    }
    match set("VISION").as_deref() {
        Some("1") => p.vision = Some(true),
        Some("0") => p.vision = Some(false),
        _ => {}
    }
    if let Some(model) = forced.or_else(|| set("MODEL")) {
        return from_gateway(&p, &model);
    }
    if p.id == "anthropic" {
        // Settings name one Claude for quick answers and one for agent work.
        let pick = |name: &str| {
            Some(claude_model_id(name))
                .filter(|m| m.starts_with("claude-"))
                .unwrap_or_else(|| p.model.clone())
        };
        return Ok(Arc::new(anthropic(
            &p,
            gateway::key(&dir, &p),
            &pick(&cfg.model),
            &pick(&cfg.agent_model),
        )?));
    }
    from_gateway(&p, &gw.model_for(&p))
}

/// An address set in the environment, with the version path of the usual one if it has none:
/// it is written both ways.
fn with_path_of(base: &str, usual: &str) -> String {
    let path = |u: &str| {
        reqwest::Url::parse(u)
            .map(|u| u.path().trim_end_matches('/').to_owned())
            .unwrap_or_default()
    };
    let base = base.trim().trim_end_matches('/');
    if path(base).is_empty() {
        format!("{base}{}", path(usual))
    } else {
        base.to_owned()
    }
}

/// A provider built from a gateway entry; its key comes from `key_env`, else the vault entry named after the id.
pub fn from_gateway(p: &GatewayProvider, model: &str) -> Result<Arc<dyn Provider>> {
    let key = gateway::key(&Config::dir(), p);
    from_gateway_with_key(p, model, key)
}

/// Same as `from_gateway` with an explicit key (a pooled key from the failover chain).
pub fn from_gateway_with_key(
    p: &GatewayProvider,
    model: &str,
    key: Option<String>,
) -> Result<Arc<dyn Provider>> {
    if p.kind == Kind::Anthropic {
        return Ok(Arc::new(anthropic(p, key, model, model)?));
    }
    if p.needs_key && key.is_none() {
        return Err(no_key(p));
    }
    if let Some(k) = key
        .as_deref()
        .filter(|k| p.base_url.contains("api.nvidia.com") && !valid_nvidia_key(k))
    {
        bail!(
            "the saved NVIDIA key isn't complete ({} characters; real keys start with nvapi- and are about 70 long). \
             Copy it again from build.nvidia.com and save it on the Model gateway page or with `ghost.exe --set-key nvidia`",
            k.chars().count()
        );
    }
    Ok(Arc::new(super::openai::OpenAi::new(
        p,
        model.to_owned(),
        key.unwrap_or_default(),
    )))
}

fn no_key(p: &GatewayProvider) -> anyhow::Error {
    anyhow!(
        "{} needs an API key: add it on the Model gateway page, or run `ghost.exe --set-key {}` (or set {})",
        p.label,
        p.id,
        p.key_env
    )
}

fn anthropic(
    p: &GatewayProvider,
    key: Option<String>,
    quick: &str,
    agent: &str,
) -> Result<Anthropic> {
    // The token belongs to Anthropic, not to whoever else speaks its format.
    let token = || env("ANTHROPIC_AUTH_TOKEN").filter(|_| p.id == "anthropic");
    let auth = key.map(Auth::ApiKey).or_else(|| token().map(Auth::Bearer));
    if p.needs_key && auth.is_none() {
        return Err(no_key(p));
    }
    Ok(Anthropic {
        name: p.id.clone(),
        label: p.label.clone(),
        vision: p.vision,
        ..Anthropic::with_endpoint(
            p.base_url.clone(),
            auth,
            claude_model_id(quick),
            claude_model_id(agent),
        )
    })
}

/// The settings' short names as current model IDs; anything else is an ID already.
pub fn claude_model_id(name: &str) -> String {
    match name.trim() {
        "haiku" => "claude-haiku-5-5",
        "sonnet" => "claude-sonnet-5-5",
        "opus" => "claude-opus-5-5",
        "fable" => "claude-fable-5-2",
        id => id,
    }
    .into()
}

/// The NIM default: NVIDIA's vision-language Nemotron, so screenshots reach the model.
pub const NVIDIA_DEFAULT_MODEL: &str = "nvidia/nemotron-3.5-super-vl-120b-a12b";

pub fn valid_nvidia_key(key: &str) -> bool {
    key.is_ascii()
        && key.starts_with("nvapi-")
        && key.len() >= 20
        && !key.contains(char::is_whitespace)
}

/// Whether a model takes pictures, by its name. This goes by families, which change less
/// often than names do. gateway.json can say otherwise (`vision`), and a server that turns a
/// picture down is believed; a model nothing is known about is told that there is a picture.
pub fn model_sees_images(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    let has = |parts: &[&str]| parts.iter().any(|p| m.contains(p));
    const SAYS_SO: &[&str] = &["-vl", "vision", "omni", "multimodal", "pixtral"];
    const BLIND: &[&str] = &[
        "gpt-oss",
        "gpt-3.5",
        "minimax-m1",
        "minimax-m2",
        "deepseek-v4-flash",
        "kimi-k2-",
        "grok-code",
        "coder",
        "embed",
        "whisper",
        "tts",
    ];
    const SEEING: &[&str] = &[
        "gpt-",
        "gemini",
        "claude",
        "grok-",
        "kimi-k",
        "minimax-m",
        "gemma-3",
        "gemma-4",
        "llama-4",
        "qwen4",
        "mistral-large-4",
        "mistral-small",
        "mistral-medium",
        "ministral",
        "deepseek-flash",
        "deepseek-v4.1",
        "glm-5.4",
        "glm-5.3-flash",
        "openrouter/auto",
    ];
    has(SAYS_SO) || (has(SEEING) && !has(BLIND))
}

// ── Sending (GhostFlow tenacity DNA: exponential backoff with jitter) ─────────

const MAX_RETRIES: u32 = 3;
/// A server that took this long to fail will take as long again: the next model is the
/// better bet than the same one.
const PATIENCE: Duration = Duration::from_secs(60);
/// Told to wait longer than this many seconds, the next key or model is the better bet too.
const LONG_WAIT: u64 = 20;
/// The least room for an answer. A model that thinks first spends its answer's room on that:
/// with a few hundred tokens the thinking ends in the middle and no answer comes at all.
const MIN_ROOM: u32 = 8_192;

pub(super) fn room_for(req: &Request<'_>) -> u32 {
    req.max_tokens.max(MIN_ROOM)
}

/// How long one call may take. Tool calls are short; a long answer needs more.
pub(super) fn call_limit(req: &Request<'_>) -> Duration {
    Duration::from_secs(if req.tools.is_empty() { 300 } else { 240 })
}

/// Sends until the server gives an answer that asking again would not change. Whether it is
/// a good one is for the caller to see.
pub(super) async fn send_with_retry(
    build: impl Fn() -> reqwest::RequestBuilder,
) -> Result<reqwest::Response> {
    let started = Instant::now();
    let mut attempt = 0;
    loop {
        let outcome = build().send().await;
        let again = attempt < MAX_RETRIES && started.elapsed() <= PATIENCE;
        let wait = match outcome {
            Ok(resp) => {
                let status = resp.status();
                let wait = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok());
                let passing = matches!(status.as_u16(), 408 | 429) || status.is_server_error();
                if !passing || !again || wait.is_some_and(|s| s > LONG_WAIT) {
                    return Ok(resp);
                }
                wait
            }
            Err(e) if again && (e.is_connect() || e.is_timeout() || e.is_request()) => None,
            Err(e) => return Err(e.into()),
        };
        let backoff_ms = wait.map(|s| s * 1000).unwrap_or(1000 << attempt);
        let jitter = (super::text::unix_ms() % 250) as u64;
        tokio::time::sleep(Duration::from_millis(backoff_ms + jitter)).await;
        attempt += 1;
    }
}

/// The body of an answer. One that is not JSON comes back as a string.
pub(super) async fn read_json(resp: reqwest::Response) -> Result<Value> {
    let bytes = resp
        .bytes()
        .await
        .context("connection lost in the middle of the answer")?;
    Ok(serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned())))
}

/// A stream that says nothing for this long has died. A model may think for a while first.
const SILENCE: Duration = Duration::from_secs(120);

/// The events of a streamed answer, one after the other.
pub(super) struct Events {
    label: String,
    resp: reqwest::Response,
    buf: Vec<u8>,
    ended: bool,
}

impl Events {
    pub(super) fn new(label: &str, resp: reqwest::Response) -> Self {
        Self {
            label: label.to_owned(),
            resp,
            buf: Vec::new(),
            ended: false,
        }
    }

    /// What the next event says; None when the stream is over.
    pub(super) async fn next(&mut self) -> Result<Option<String>> {
        loop {
            while let Some(end) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=end).collect();
                if let Some(data) = String::from_utf8_lossy(&line).trim().strip_prefix("data:") {
                    return Ok(Some(data.trim().to_owned()));
                }
            }
            if self.ended {
                return Ok(None);
            }
            let chunk = tokio::time::timeout(SILENCE, self.resp.chunk())
                .await
                .map_err(|_| anyhow!("{}: timed out, the answer stopped coming", self.label))?
                .with_context(|| {
                    format!(
                        "{}: connection lost in the middle of the answer",
                        self.label
                    )
                })?;
            match chunk {
                Some(c) => self.buf.extend_from_slice(&c),
                None => {
                    // The last line may come without its line break.
                    self.ended = true;
                    self.buf.push(b'\n');
                }
            }
        }
    }
}

/// The client of all model services. One for all of them: the next call goes out over the
/// connection that is still open, where a new one took up to half a second every time.
pub(super) fn http() -> reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(600))
                .connect_timeout(Duration::from_secs(20))
                // Services close a quiet connection after a minute or so; one that was closed
                // is noticed and not used again.
                .pool_idle_timeout(Duration::from_secs(90))
                .tcp_keepalive(Duration::from_secs(30))
                .build()
                .expect("reqwest client")
        })
        .clone()
}

/// What an error answer says, in whichever of the usual places it says it.
pub(super) fn error_text(body: &Value) -> String {
    // Gemini puts its errors in a list.
    let v = body.as_array().and_then(|a| a.first()).unwrap_or(body);
    let e = &v["error"];
    let said = [
        &e["message"],
        e,
        &v["message"],
        &v["detail"],
        &v["title"],
        v,
    ]
    .into_iter()
    .find_map(|x| x.as_str().filter(|s| !s.trim().is_empty()));
    let Some(said) = said else {
        return v.to_string();
    };
    // OpenRouter passes on what the service behind it said.
    match e["metadata"]["raw"].as_str() {
        Some(raw) => format!("{said}: {raw}"),
        None => said.to_owned(),
    }
}

pub(super) fn api_error(
    provider: &str,
    status: reqwest::StatusCode,
    body: &Value,
) -> anyhow::Error {
    anyhow!(
        "{provider} API error {status}: {}",
        super::text::truncate_chars(&error_text(body), 500)
    )
}

/// Whether a refusal means that the model itself is no longer there.
pub(super) fn model_is_gone(status: reqwest::StatusCode, said: &str) -> bool {
    let said = said.to_ascii_lowercase();
    let says = |parts: &[&str]| parts.iter().any(|p| said.contains(p));
    match status.as_u16() {
        // The model is there, but not for a request like this one.
        404 | 410 => !says(&["endpoints found that support"]),
        400 | 422 => {
            says(&["model"])
                && says(&[
                    "not found",
                    "not exist",
                    "no longer",
                    "unknown model",
                    "invalid model",
                    "not a valid model",
                    "decommissioned",
                    "deprecated",
                    "retired",
                ])
        }
        _ => false,
    }
}

/// Runs one call and records how it went, under the model that was asked for: servers answer
/// with another name.
pub(super) async fn recorded(
    provider: &str,
    model: &str,
    call: impl std::future::Future<Output = Result<Response>>,
) -> Result<Response> {
    use super::failover::{classify, Why};
    let pool = &*super::core_supervisor::MODEL_POOL;
    pool.acquire_slot(provider, model);
    let _slot = scopeguard::guard((), |_| pool.release_slot(provider, model));
    let started = Instant::now();
    let result = call.await.map(|r| Response {
        provider: provider.to_owned(),
        ..r
    });
    match &result {
        Ok(_) => pool.record_latency_success(provider, model, started.elapsed().as_millis() as f64),
        // A request the server cannot accept says nothing about the server.
        Err(e) if !matches!(classify(&format!("{e:#}")), None | Some(Why::Unfit)) => {
            pool.record_endpoint_failure(provider, model)
        }
        Err(_) => {}
    }
    result
}

// ── Anthropic ────────────────────────────────────────────────────────────────

#[derive(Clone)]
pub enum Auth {
    ApiKey(String),
    Bearer(String),
}

pub struct Anthropic {
    client: reqwest::Client,
    name: String,
    label: String,
    base: String,
    auth: Option<Auth>,
    quick_model: String,
    agent_model: String,
    vision: Option<bool>,
}

impl Anthropic {
    pub fn with_endpoint(
        base: String,
        auth: Option<Auth>,
        quick_model: String,
        agent_model: String,
    ) -> Self {
        Self {
            client: http(),
            name: "anthropic".into(),
            label: "Anthropic".into(),
            base: base.trim_end_matches('/').to_owned(),
            auth,
            quick_model,
            agent_model,
            vision: None,
        }
    }

    fn asked(&self, req: &Request<'_>) -> &str {
        if req.agent_model {
            &self.agent_model
        } else {
            &self.quick_model
        }
    }

    /// Where a reply came from: its thinking is worth something only there.
    fn origin(&self, model: &str) -> String {
        format!("{} {model}", self.base)
    }

    fn sees(&self, model: &str) -> bool {
        self.vision.unwrap_or_else(|| model_sees_images(model))
    }

    fn body(&self, req: &Request<'_>, model: &str) -> (Value, Vec<&'static str>) {
        let mut betas = Vec::new();
        let (from, sees) = (self.origin(model), self.sees(model));
        let mut body = json!({
            "model": model,
            "max_tokens": room_for(req),
            "system": req.system,
            "messages": req.messages.iter().map(|m| anthropic_message(m, &from, sees)).collect::<Vec<_>>(),
        });
        // Other makers' services take the format, not everything Claude can be told with it.
        if model.starts_with("claude-") {
            body["output_config"] = json!({ "effort": req.effort.as_str() });
            body["cache_control"] = json!({ "type": "ephemeral" });
        }
        if !req.tools.is_empty() {
            body["tools"] = json!(req
                .tools
                .iter()
                .map(|t| json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": super::catalog::schema_for_model(&t.input_schema)
                }))
                .collect::<Vec<_>>());
        }
        // Server-side refusal fallback, routed by refusal category.
        if ["claude-opus-5-5", "claude-sonnet-5-5"].contains(&model)
            || model.starts_with("claude-fable-5")
        {
            body["fallbacks"] = json!("default");
            betas.push("server-side-fallback-2026-07-01");
        }
        (body, betas)
    }

    async fn ask(&self, req: &Request<'_>, mut model: String) -> Result<Response> {
        let url = format!("{}/v1/messages", self.base);
        let mut replaced = false;
        loop {
            let (body, betas) = self.body(req, &model);
            let resp = send_with_retry(|| {
                let mut rb = self
                    .client
                    .post(&url)
                    .timeout(call_limit(req))
                    .header("anthropic-version", "2026-10-21")
                    .header("content-type", "application/json")
                    .json(&body);
                let mut all_betas = betas.clone();
                match &self.auth {
                    Some(Auth::ApiKey(k)) => rb = rb.header("x-api-key", k),
                    Some(Auth::Bearer(t)) => {
                        rb = rb.header("authorization", format!("Bearer {t}"));
                        all_betas.push("oauth-2025-04-20");
                    }
                    None => {}
                }
                if !all_betas.is_empty() {
                    rb = rb.header("anthropic-beta", all_betas.join(","));
                }
                rb
            })
            .await
            .with_context(|| format!("calling {}", self.label))?;
            let status = resp.status();
            let val = read_json(resp).await?;
            if status.is_success() {
                return Ok(parse_anthropic(val, &model, &self.origin(&model)));
            }
            if !replaced && model_is_gone(status, &error_text(&val)) {
                replaced = true;
                let key = match &self.auth {
                    Some(Auth::ApiKey(k)) => Some(k.as_str()),
                    _ => None,
                };
                if let Some(new) =
                    gateway::stand_in(&self.name, Kind::Anthropic, &self.base, key, &model).await
                {
                    model = new;
                    continue;
                }
            }
            return Err(api_error(&self.label, status, &val));
        }
    }
}

fn anthropic_message(m: &Msg, from: &str, sees: bool) -> Value {
    // Only letters, digits, "_" and "-" are taken in the id of a call; one that another
    // service made may hold others.
    let id = |id: &str| {
        id.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
    };
    // An empty text is refused.
    let text = |t: &str| (!t.trim().is_empty()).then(|| json!({ "type": "text", "text": t }));
    match m.role {
        Role::Assistant => {
            if let Some(own) = m.raw.as_ref().filter(|r| r["from"] == from) {
                return json!({ "role": "assistant", "content": own["content"] });
            }
            let mut content: Vec<Value> = m
                .blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Text(t) => text(t),
                    Block::ToolUse { id: call, name, input } => {
                        // Arguments that could not be read are a string here, which is refused too.
                        let input = if input.is_object() { input.clone() } else { json!({ "arguments": input }) };
                        Some(json!({ "type": "tool_use", "id": id(call), "name": name, "input": input }))
                    }
                    _ => None,
                })
                .collect();
            if content.is_empty() {
                content.extend(text("(no reply)"));
            }
            json!({ "role": "assistant", "content": content })
        }
        Role::User => {
            let image = |i: &Image| {
                if sees {
                    json!({ "type": "image", "source": { "type": "base64", "media_type": i.media_type, "data": i.data_b64 } })
                } else {
                    json!({ "type": "text", "text": "[An image was attached here, but this model can't see images.]" })
                }
            };
            let content: Vec<Value> = m
                .blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Text(t) => text(t),
                    Block::Image(i) => Some(image(i)),
                    Block::ToolResult { id: call, text: said, image: img, is_error } => {
                        let mut inner = vec![text(said).unwrap_or_else(|| json!({ "type": "text", "text": "(no output)" }))];
                        inner.extend(img.as_ref().map(image));
                        Some(json!({ "type": "tool_result", "tool_use_id": id(call), "content": inner, "is_error": is_error }))
                    }
                    Block::ToolUse { .. } => None,
                })
                .collect();
            json!({ "role": "user", "content": content })
        }
    }
}

#[async_trait]
impl Provider for Anthropic {
    fn name(&self) -> &str {
        &self.name
    }

    fn model(&self) -> String {
        gateway::current_model(&self.base, &self.quick_model)
    }

    fn sees_images(&self) -> bool {
        self.sees(&self.model())
    }

    async fn complete(&self, req: &Request<'_>) -> Result<Response> {
        let model = gateway::current_model(&self.base, self.asked(req));
        recorded(&self.name, &model, self.ask(req, model.clone())).await
    }
}

/// `from` is where the reply came from.
pub fn parse_anthropic(val: Value, requested_model: &str, from: &str) -> Response {
    let content = val["content"].as_array().cloned().unwrap_or_default();
    let mut blocks = Vec::new();
    for b in &content {
        match b["type"].as_str() {
            Some("text") => blocks.push(Block::Text(
                b["text"].as_str().unwrap_or_default().to_owned(),
            )),
            Some("tool_use") => blocks.push(Block::ToolUse {
                id: b["id"].as_str().unwrap_or_default().to_owned(),
                name: b["name"].as_str().unwrap_or_default().to_owned(),
                input: b["input"].clone(),
            }),
            _ => {}
        }
    }
    let stop = match val["stop_reason"].as_str().unwrap_or("end_turn") {
        "end_turn" | "stop_sequence" => Stop::EndTurn,
        "tool_use" => Stop::ToolUse,
        "max_tokens" | "model_context_window_exceeded" => Stop::MaxTokens,
        "refusal" => {
            let d = &val["stop_details"];
            let category = d["category"].as_str().unwrap_or("unspecified");
            let explanation = d["explanation"].as_str().unwrap_or("");
            Stop::Refusal(format!(
                "{category}{}",
                if explanation.is_empty() {
                    String::new()
                } else {
                    format!(": {explanation}")
                }
            ))
        }
        other => Stop::Other(other.to_owned()),
    };
    let u = &val["usage"];
    Response {
        blocks,
        raw: Some(json!({ "from": from, "content": content })),
        stop,
        usage: Usage {
            input: u["input_tokens"].as_u64().unwrap_or(0),
            output: u["output_tokens"].as_u64().unwrap_or(0),
            cache_read: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
        },
        model: val["model"].as_str().unwrap_or(requested_model).to_owned(),
        provider: String::new(),
    }
}

// ── Scripted (tests and --selftest) ──────────────────────────────────────────

pub struct Captured {
    pub system: String,
    pub messages: Vec<Msg>,
    pub tool_names: Vec<String>,
}

type Script = dyn Fn(&Request<'_>, usize) -> Response + Send + Sync;

/// Deterministic provider: a closure decides each reply from the request.
pub struct Scripted {
    script: Box<Script>,
    calls: Mutex<Vec<Captured>>,
}

impl Scripted {
    pub fn new(
        script: impl Fn(&Request<'_>, usize) -> Response + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            script: Box::new(script),
            calls: Mutex::new(Vec::new()),
        })
    }
    pub fn calls(&self) -> std::sync::MutexGuard<'_, Vec<Captured>> {
        self.calls.lock().unwrap()
    }
    pub fn text(s: &str) -> Response {
        Response {
            blocks: vec![Block::Text(s.into())],
            raw: None,
            stop: Stop::EndTurn,
            usage: Usage::default(),
            model: "scripted".into(),
            provider: String::new(),
        }
    }
    pub fn tool(id: &str, name: &str, input: Value) -> Response {
        Response {
            blocks: vec![Block::ToolUse {
                id: id.into(),
                name: name.into(),
                input,
            }],
            raw: None,
            stop: Stop::ToolUse,
            usage: Usage::default(),
            model: "scripted".into(),
            provider: String::new(),
        }
    }
}

#[async_trait]
impl Provider for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }
    async fn complete(&self, req: &Request<'_>) -> Result<Response> {
        let n = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(Captured {
                system: req.system.to_owned(),
                messages: req.messages.to_vec(),
                tool_names: req.tools.iter().map(|t| t.name.clone()).collect(),
            });
            calls.len() - 1
        };
        Ok((self.script)(req, n))
    }
}

/// The last user-visible text of a request (for scripted routing in tests).
pub fn last_user_text(req: &Request<'_>) -> String {
    req.messages
        .iter()
        .rev()
        .find(|m| m.role == Role::User)
        .map(|m| {
            m.blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Text(t) => Some(t.clone()),
                    Block::ToolResult { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_names_map_to_current_ids() {
        assert_eq!(claude_model_id("haiku"), "claude-haiku-5-5");
        assert_eq!(claude_model_id("sonnet"), "claude-sonnet-5-5");
        assert_eq!(claude_model_id("opus"), "claude-opus-5-5");
        assert_eq!(claude_model_id("claude-opus-4-8"), "claude-opus-4-8");
        assert_eq!(
            claude_model_id("glm-5.4"),
            "glm-5.4",
            "other services speak this format too"
        );
    }

    #[test]
    fn anthropic_body_round_trips_tool_results_and_raw_content() {
        let p = Anthropic::with_endpoint(
            "https://api.anthropic.com/".into(),
            None,
            "claude-haiku-5-5".into(),
            "claude-opus-5-5".into(),
        );
        let raw = json!([
            { "type": "thinking", "thinking": "", "signature": "sig" },
            { "type": "tool_use", "id": "toolu_1", "name": "list_dir", "input": { "path": "C:\\" } }
        ]);
        let mut msgs = vec![
            Msg::user_text("hi"),
            Msg {
                role: Role::Assistant,
                blocks: vec![Block::ToolUse {
                    id: "toolu_1".into(),
                    name: "list_dir".into(),
                    input: json!({ "path": "C:\\" }),
                }],
                raw: Some(json!({ "from": p.origin("claude-opus-5-5"), "content": raw })),
            },
            Msg {
                role: Role::User,
                blocks: vec![
                    Block::ToolResult {
                        id: "toolu_1".into(),
                        text: "a.txt".into(),
                        image: None,
                        is_error: false,
                    },
                    Block::ToolResult {
                        id: "functions.list_dir:0".into(),
                        text: "denied".into(),
                        image: None,
                        is_error: true,
                    },
                ],
                raw: None,
            },
        ];
        let tools = vec![ToolSpec {
            name: "list_dir".into(),
            description: "d".into(),
            input_schema: json!({"type":"object"}),
        }];
        let ask = |msgs: &[Msg], model: &str, agent_model: bool| {
            let req = Request {
                system: "sys",
                messages: msgs,
                tools: &tools,
                max_tokens: 600,
                effort: Effort::Medium,
                agent_model,
            };
            assert_eq!(
                p.asked(&req),
                if agent_model {
                    "claude-opus-5-5"
                } else {
                    "claude-haiku-5-5"
                }
            );
            p.body(&req, model)
        };
        let (body, betas) = ask(&msgs, "claude-opus-5-5", true);
        assert_eq!(betas, vec!["server-side-fallback-2026-07-01"]);
        assert_eq!(body["fallbacks"], "default");
        assert!(body.get("temperature").is_none());
        assert!(body.get("thinking").is_none());
        assert_eq!(body["output_config"]["effort"], "medium");
        assert_eq!(
            body["max_tokens"], MIN_ROOM,
            "room to think before a short answer"
        );
        assert_eq!(
            body["messages"][1]["content"], raw,
            "assistant content must be replayed unchanged"
        );
        let results = body["messages"][2]["content"].as_array().unwrap();
        assert_eq!(results.len(), 2, "all tool results in one user message");
        assert_eq!(results[1]["is_error"], true);
        assert_eq!(
            results[1]["tool_use_id"], "functions_list_dir_0",
            "only the letters it takes"
        );
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");

        let (body, betas) = ask(&msgs, "claude-haiku-5-5", false);
        assert!(betas.is_empty() && body.get("fallbacks").is_none());
        assert_eq!(
            body["messages"][1]["content"].as_array().unwrap().len(),
            1,
            "another model's thinking stays out"
        );
        // A service of another maker that speaks the same format gets nothing but the format.
        msgs[1].blocks[0] = Block::ToolUse {
            id: "a".into(),
            name: "list_dir".into(),
            input: json!("{broken"),
        };
        let (body, _) = ask(&msgs, "glm-5.4", false);
        assert!(body.get("output_config").is_none() && body.get("cache_control").is_none());
        assert!(body["messages"][1]["content"][0]["input"].is_object());
    }

    #[test]
    fn keys_and_addresses_are_read_as_people_write_them() {
        assert!(
            !valid_nvidia_key("nvapi-यहाँ-अपनी-key-डालो"),
            "launcher placeholder rejected"
        );
        assert!(!valid_nvidia_key("sk-ant-abc"));
        assert!(valid_nvidia_key("nvapi-AbCdEf0123456789xyz"));
        assert!(
            !valid_nvidia_key("nvapi-abcd"),
            "10-character truncated key rejected"
        );
        assert_eq!(
            with_path_of("http://10.0.0.2:8000", "https://api.openai.com/v1"),
            "http://10.0.0.2:8000/v1"
        );
        assert_eq!(
            with_path_of("http://10.0.0.2:8000/api/", "https://api.openai.com/v1"),
            "http://10.0.0.2:8000/api"
        );
        assert_eq!(
            with_path_of("https://proxy.example.com", "https://api.anthropic.com"),
            "https://proxy.example.com"
        );
    }

    #[test]
    fn who_sees_pictures_goes_by_the_family() {
        for sees in [
            NVIDIA_DEFAULT_MODEL,
            "minimaxai/minimax-m3.1-flash",
            "gemini-flash-latest",
            "google/gemini-4-neon",
            "gpt-6-luna",
            "anthropic/claude-sonnet-5.5",
            "grok-4.7",
            "deepseek-flash",
            "deepseek/deepseek-v4.1-flash",
            "openrouter/auto",
            "mistral-large-4-0",
            "moonshotai/kimi-k3.1-pro",
            "zai-org/GLM-5.3-Flash",
            "qwen2.5-vl:7b",
            "google/gemma-4-31b-it",
        ] {
            assert!(model_sees_images(sees), "{sees}");
        }
        for blind in [
            "openai/gpt-oss-120b",
            "minimaxai/minimax-m2.7",
            "deepseek-v4-pro",
            "deepseek-ai/deepseek-v4-flash",
            "z-ai/glm-5.2",
            "nvidia/nemotron-3.5-lightning-30b-a3b",
            "llama-3.3-70b-versatile",
            "qwen3-0.6b",
            "some-model",
        ] {
            assert!(!model_sees_images(blind), "{blind}");
        }
    }

    #[test]
    fn errors_are_read_in_every_shape() {
        for said in [
            json!([{ "error": { "code": 404, "message": "gone", "status": "NOT_FOUND" } }]),
            json!({ "error": { "message": "gone" } }),
            json!({ "error": "gone" }),
            json!({ "message": "gone" }),
            json!({ "title": "Gone", "status": 410, "detail": "gone" }),
            json!("gone"),
        ] {
            assert_eq!(error_text(&said), "gone", "{said}");
        }
        let wrapped = json!({ "error": { "message": "Provider returned error", "metadata": { "raw": "image too large" } } });
        assert_eq!(
            error_text(&wrapped),
            "Provider returned error: image too large"
        );
        let listed = json!({ "detail": [{ "loc": ["body", "messages"], "msg": "Extra inputs are not permitted" }] });
        assert!(error_text(&listed).contains("Extra inputs"));

        let gone = |code: u16, said: &str| {
            model_is_gone(reqwest::StatusCode::from_u16(code).unwrap(), said)
        };
        assert!(gone(404, "models/gemini-2.0-flash is no longer available") && gone(410, ""));
        assert!(gone(400, "The model `x` has been decommissioned") && gone(400, "Model Not Exist"));
        assert!(!gone(404, "No endpoints found that support image input"));
        assert!(!gone(400, "messages: field required") && !gone(429, "model not found"));
    }

    #[test]
    fn parses_refusal_and_usage() {
        let r = parse_anthropic(
            json!({
                "content": [], "stop_reason": "refusal",
                "stop_details": { "type": "refusal", "category": "cyber", "explanation": "x" },
                "usage": { "input_tokens": 10, "output_tokens": 2, "cache_read_input_tokens": 7 }
            }),
            "m",
            "here",
        );
        assert_eq!(r.stop, Stop::Refusal("cyber: x".into()));
        assert_eq!(
            (r.usage.cache_read, r.raw.unwrap()["from"].as_str()),
            (7, Some("here"))
        );
    }
}
