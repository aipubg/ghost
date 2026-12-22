//! Credential pools and provider failover.
//!
//! A provider can have several keys: the usual one, plus vault entries named
//! `<id>-2` … `<id>-5`. When a call fails for a reason another key, model or
//! provider could fix (rate limit, quota, overload, server error, bad or
//! expired key, network, a model that cannot take such a request), the next
//! entry in the chain is tried and the failing one rests for a while. Errors
//! that are about the request itself (bad arguments, refusal) are returned as
//! they are: another provider would fail the same way, or worse, do something
//! different.
//!
//! A request with a picture in it goes to the entries that can see it first.

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::gateway::{self, Gateway, GatewayProvider};
use super::provider::{self, Block, Provider, Request, Response};

/// Extra pooled keys per provider (`<id>-2` … `<id>-<1+POOL_EXTRA>`).
pub const POOL_EXTRA: usize = 4;
/// Other models of the main provider tried after its keys.
const MAX_OTHER_MODELS: usize = 3;
/// Other ready providers tried after the main one.
const MAX_OTHER_PROVIDERS: usize = 2;

pub struct Entry {
    /// "nvidia:some/model", "nvidia:some/model key 2"…
    pub label: String,
    pub provider_id: String,
    /// Which of the provider's keys it uses; 1 is the usual one.
    pub key: usize,
    pub provider: Arc<dyn Provider>,
}

impl Entry {
    fn resting(&self, picture: bool) -> bool {
        is_resting(&self.label) || (picture && is_resting(&self.eyes()))
    }

    /// What rests when only pictures fail.
    fn eyes(&self) -> String {
        format!("{} (pictures)", self.label)
    }

    fn rest(&self, why: Why, picture: bool, took: Duration) {
        // A service that checks pictures and is down, say, is no reason to keep words away too.
        if picture && matches!(why, Why::Down | Why::BadModel) {
            rest(&self.eyes(), why, took);
        } else {
            rest(&self.label, why, took);
        }
    }
}

pub struct Failover {
    entries: Vec<Entry>,
}

fn resting() -> &'static Mutex<HashMap<String, Instant>> {
    static R: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Why {
    RateLimit,
    Quota,
    BadKey,
    BadModel,
    /// This model cannot take the request as it is; another one may.
    Unfit,
    Down,
    Network,
}

fn rest(label: &str, why: Why, took: Duration) {
    let secs = match why {
        Why::RateLimit => 60,
        Why::Quota | Why::BadKey | Why::BadModel => 30 * 60,
        Why::Down => 120,
        Why::Network => 20,
        // The next request may suit it.
        Why::Unfit => return,
    };
    // It took minutes to fail. Asking it again in a moment would cost those minutes again.
    let secs = if took > Duration::from_secs(60) {
        secs.max(10 * 60)
    } else {
        secs
    };
    resting()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(label.to_owned(), Instant::now() + Duration::from_secs(secs));
}

fn is_resting(label: &str) -> bool {
    let mut map = resting().lock().unwrap_or_else(|p| p.into_inner());
    match map.get(label) {
        Some(until) if *until > Instant::now() => true,
        Some(_) => {
            map.remove(label);
            false
        }
        None => false,
    }
}

/// The HTTP status an error tells of: "NVIDIA NIM API error 429 Too Many Requests: …".
fn status_of(err: &str) -> Option<u16> {
    let rest = ["api error ", "http ", "status "]
        .iter()
        .find_map(|w| err.split(w).nth(1))
        .unwrap_or(err);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let code = rest.get(..3).filter(|_| digits == 3)?.parse().ok()?;
    (400..600).contains(&code).then_some(code)
}

/// The user stopped it: never "fail over" a stop.
fn stopped(err: &str) -> bool {
    err.contains("stopped by the user") || err.contains("cancelled")
}

/// Would a different key, model or provider plausibly succeed where this one failed?
pub fn classify(err: &str) -> Option<Why> {
    let t = err.to_ascii_lowercase();
    if stopped(&t) {
        return None;
    }
    let has = |needles: &[&str]| needles.iter().any(|n| t.contains(n));
    let bad_key = || {
        has(&[
            "invalid api key",
            "invalid_api_key",
            "invalid x-api-key",
            "incorrect api key",
            "api key not valid",
            "api_key_invalid",
            "api key expired",
        ])
    };
    // Gemini speaks of a quota when it means so many a minute, which is over in a moment.
    let spent = || {
        has(&[
            "quota",
            "billing",
            "credit",
            "insufficient balance",
            "payment required",
        ]) && (has(&["insufficient", "per day", "perday", "daily"])
            || !has(&["per minute", "perminute", "retry in", "try again in"]))
    };
    let Some(status) = status_of(&t) else {
        return if spent() {
            Some(Why::Quota)
        } else if has(&["rate limit", "rate_limit", "too many requests"]) {
            Some(Why::RateLimit)
        } else if bad_key()
            || has(&[
                "unauthorized",
                "forbidden",
                "authentication",
                "permission denied",
                "expired",
            ])
        {
            Some(Why::BadKey)
        } else if has(&[
            "not found",
            "model_not_found",
            "unknown model",
            "does not exist",
        ]) {
            Some(Why::BadModel)
        } else if has(&[
            "overloaded",
            " 500",
            " 502",
            " 503",
            " 504",
            " 529",
            "server error",
            "server had an error",
            "bad gateway",
            "service unavailable",
            "gateway timeout",
        ]) {
            Some(Why::Down)
        } else if has(&[
            "timed out",
            "timeout",
            "connection",
            "dns",
            "error sending request",
            "unexpected eof",
            "broken pipe",
        ]) {
            Some(Why::Network)
        } else {
            None
        };
    };
    match status {
        402 => Some(Why::Quota),
        408 => Some(Why::Network),
        413 => Some(Why::Unfit),
        429 => Some(if spent() { Why::Quota } else { Why::RateLimit }),
        500.. => Some(Why::Down),
        401 => Some(Why::BadKey),
        403 if spent() || has(&["limit exceeded"]) => Some(Why::Quota),
        // A key that is good for other models.
        403 if has(&[
            "access to model",
            "access to the model",
            "access to this model",
        ]) =>
        {
            Some(Why::BadModel)
        }
        403 => Some(Why::BadKey),
        _ if bad_key() => Some(Why::BadKey),
        _ if spent() => Some(Why::Quota),
        _ if reqwest::StatusCode::from_u16(status)
            .is_ok_and(|s| provider::model_is_gone(s, &t)) =>
        {
            Some(Why::BadModel)
        }
        // What one model cannot take, another one may.
        _ if has(&[
            "not support",
            "unsupported",
            "endpoints found",
            "context length",
            "context_length",
            "context window",
            "too long",
            "too large",
            "too many tokens",
            "maximum",
            "unexpected role",
            "must alternate",
            "tool choice",
            "tool-call-parser",
            "schema",
            "invalid json payload",
            "reasoning",
            "thinking",
            "thought_signature",
        ]) =>
        {
            Some(Why::Unfit)
        }
        _ => None,
    }
}

/// Whether it is worth trying again in a moment: whoever failed was busy or out of reach.
pub fn passing(err: &str) -> bool {
    err.split(BETWEEN)
        .any(|e| matches!(classify(e), Some(Why::RateLimit | Why::Down | Why::Network)))
}

/// Between the errors of several entries.
const BETWEEN: &str = " | ";

fn has_picture(req: &Request<'_>) -> bool {
    let shows = |b: &Block| {
        matches!(
            b,
            Block::Image(_) | Block::ToolResult { image: Some(_), .. }
        )
    };
    req.messages.iter().flat_map(|m| &m.blocks).any(shows)
}

/// What has been tried for one request.
#[derive(Default)]
struct Tried<'a> {
    errors: Vec<(&'a Entry, anyhow::Error)>,
    /// What would fail the same way: all entries of a provider, or those that use one key.
    hopeless: Vec<(&'a str, Option<usize>)>,
}

impl<'a> Tried<'a> {
    fn failed(&mut self, e: &'a Entry, why: Option<Why>, err: anyhow::Error) {
        match why {
            Some(Why::BadKey) => self.hopeless.push((&e.provider_id, Some(e.key))),
            Some(Why::Network) => self.hopeless.push((&e.provider_id, None)),
            _ => {}
        }
        self.errors.push((e, err));
    }

    fn skips(&self, e: &Entry) -> bool {
        self.errors.iter().any(|(t, _)| std::ptr::eq(*t, e))
            || self
                .hopeless
                .iter()
                .any(|(id, key)| *id == e.provider_id && key.is_none_or(|k| k == e.key))
    }

    fn told(&self) -> String {
        let one = |(e, err): &(&Entry, anyhow::Error)| {
            format!(
                "{}: {}",
                e.label,
                super::text::preview(&format!("{err:#}"), 160)
            )
        };
        self.errors
            .iter()
            .map(one)
            .collect::<Vec<_>>()
            .join(BETWEEN)
    }

    fn give_up(mut self) -> anyhow::Error {
        match self.errors.len() {
            0 => anyhow!("no model is configured"),
            1 => self.errors.remove(0).1,
            _ => anyhow!("every configured model failed — {}", self.told()),
        }
    }
}

impl Failover {
    pub fn new(entries: Vec<Entry>) -> Self {
        Self { entries }
    }

    /// Who is asked, in turn. Those that rest come last; if everybody rests, they are still
    /// tried. A picture goes to those who see it first, rested or not: what one that cannot
    /// see it says about it is no answer.
    fn order(&self, picture: bool) -> Vec<&Entry> {
        let mut order: Vec<&Entry> = self.entries.iter().collect();
        order.sort_by_cached_key(|e| (picture && !e.provider.sees_images(), e.resting(picture)));
        order
    }

    async fn ask<'a>(&'a self, req: &Request<'_>, mut tried: Tried<'a>) -> Result<Response> {
        let picture = has_picture(req);
        let order = self.order(picture);
        for (i, e) in order.iter().enumerate() {
            if tried.skips(e) {
                continue;
            }
            let saw = picture && e.provider.sees_images();
            let started = Instant::now();
            let err = match e.provider.complete(req).await {
                Ok(r) => {
                    // It turned the picture down and answered without it.
                    if saw
                        && !e.provider.sees_images()
                        && order[i + 1..]
                            .iter()
                            .any(|n| !tried.skips(n) && n.provider.sees_images())
                    {
                        tried.failed(e, None, anyhow!("takes no pictures"));
                        continue;
                    }
                    if !tried.errors.is_empty() {
                        tracing::info!("failover: answered by {} after {}", e.label, tried.told());
                    }
                    return Ok(r);
                }
                Err(err) => err,
            };
            let msg = format!("{err:#}");
            let why = classify(&msg);
            // The fault is in the request: nobody would take it. If a stand-in says so, it may
            // only be different from the one that was meant to answer.
            if stopped(&msg) || (why.is_none() && tried.errors.is_empty()) {
                return Err(err);
            }
            tracing::warn!(
                "failover: {} failed ({why:?}): {}",
                e.label,
                super::text::preview(&msg, 200)
            );
            if let Some(why) = why {
                e.rest(why, picture, started.elapsed());
            }
            tried.failed(e, why, err);
        }
        Err(tried.give_up())
    }
}

#[async_trait]
impl Provider for Failover {
    fn name(&self) -> &str {
        self.entries
            .first()
            .map(|e| e.provider.name())
            .unwrap_or("none")
    }

    fn model(&self) -> String {
        self.entries
            .first()
            .map(|e| e.provider.model())
            .unwrap_or_default()
    }

    fn sees_images(&self) -> bool {
        self.entries.iter().any(|e| e.provider.sees_images())
    }

    async fn complete(&self, req: &Request<'_>) -> Result<Response> {
        self.ask(req, Tried::default()).await
    }

    /// Streams from the first entry; if it fails for a reason another one could fix,
    /// the rest of the chain answers in one piece.
    async fn stream_complete(
        &self,
        req: &Request<'_>,
        on_delta: &(dyn for<'d> Fn(&'d str) + Send + Sync),
    ) -> Result<Response> {
        let picture = has_picture(req);
        let order = self.order(picture);
        let mut tried = Tried::default();
        let shown = Mutex::new(String::new());
        if let Some(first) = order.first().copied().filter(|e| !e.resting(picture)) {
            let saw = picture
                && first.provider.sees_images()
                && order[1..].iter().any(|e| e.provider.sees_images());
            // It turned the picture down and goes on without it: somebody else is asked.
            let turned_down = || saw && !first.provider.sees_images();
            let pass = |t: &str| {
                if !turned_down() {
                    shown.lock().unwrap_or_else(|p| p.into_inner()).push_str(t);
                    on_delta(t);
                }
            };
            let started = Instant::now();
            match first.provider.stream_complete(req, &pass).await {
                Ok(r) if !turned_down() => return Ok(r),
                Ok(_) => tried.failed(first, None, anyhow!("takes no pictures")),
                Err(e) => match classify(&format!("{e:#}")) {
                    Some(why) if order.len() > 1 => {
                        first.rest(why, picture, started.elapsed());
                        tried.failed(first, Some(why), e);
                    }
                    _ => return Err(e),
                },
            }
        }
        let r = self.ask(req, tried).await?;
        let text = r.text();
        let shown = shown.into_inner().unwrap_or_else(|p| p.into_inner());
        // The beginning may have been seen already, before the line broke.
        let new = match text.strip_prefix(shown.as_str()) {
            Some(rest) => rest.to_owned(),
            None => format!("\n\n{text}"),
        };
        if !new.trim().is_empty() {
            on_delta(&new);
        }
        Ok(r)
    }
}

/// Vault names of the extra pooled keys for a provider id.
pub fn pool_names(id: &str) -> Vec<String> {
    (2..=1 + POOL_EXTRA).map(|n| format!("{id}-{n}")).collect()
}

/// Extra keys saved for this provider (not counting its main key).
pub fn pooled_keys(dir: &std::path::Path, id: &str) -> Vec<(String, String)> {
    pool_names(id)
        .into_iter()
        .filter_map(|name| match super::vault::get(dir, &name) {
            Ok(Some(k)) if !k.trim().is_empty() => Some((name, k.trim().to_owned())),
            _ => None,
        })
        .collect()
}

/// Wrap the chosen provider in a failover chain: its pooled keys, its other models, then other
/// ready providers. With nothing to add, the provider is returned as it is.
pub fn wrap(primary: Arc<dyn Provider>, dir: &std::path::Path) -> Arc<dyn Provider> {
    let Ok(gw) = Gateway::load(dir) else {
        return primary;
    };
    let (id, model) = (primary.name().to_owned(), primary.model());
    if id == "scripted" {
        return primary;
    }
    // A stand-in must be able to do the work: an answer from a tiny model is worse than an
    // error, because it looks like a result.
    let able = |p: &GatewayProvider, m: &str| {
        !m.trim().is_empty() && Gateway::fits(p, m, "general", true, 0)
    };
    let usable = |p: &GatewayProvider| gateway::ready(dir, p) && gateway::running(p);
    let models = |p: &GatewayProvider| -> Vec<String> {
        let mut all: Vec<String> = std::iter::once(&p.model)
            .chain(&p.models)
            .filter(|m| able(p, m))
            .cloned()
            .collect();
        let mut seen = std::collections::HashSet::new();
        all.retain(|m| seen.insert(m.clone()));
        all
    };
    // Each model rests on its own: one that fails says nothing about its neighbours.
    let mut entries = vec![Entry {
        label: format!("{id}:{model}"),
        provider_id: id.clone(),
        key: 1,
        provider: primary.clone(),
    }];
    let mut add = |p: &GatewayProvider, m: &str, key: Option<(usize, String)>| {
        let (number, key) = match key {
            Some((n, k)) => (n, Some(k)),
            None => (1, gateway::key(dir, p)),
        };
        let label = if number == 1 {
            format!("{}:{m}", p.id)
        } else {
            format!("{}:{m} key {number}", p.id)
        };
        if entries.iter().any(|e| e.label == label) {
            return;
        }
        match provider::from_gateway_with_key(p, m, key) {
            Ok(provider) => entries.push(Entry {
                label,
                provider_id: p.id.clone(),
                key: number,
                provider,
            }),
            Err(e) => tracing::warn!("failover: {label} left out: {e:#}"),
        }
    };
    let main = gw.find(&id);
    if let Some(p) = main {
        for (name, key) in pooled_keys(dir, &id) {
            let number = name
                .rsplit('-')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(2);
            add(p, &model, Some((number, key)));
        }
        // If one model of a service is gone or busy, its neighbour may not be.
        models(p)
            .iter()
            .filter(|m| **m != model)
            .take(MAX_OTHER_MODELS)
            .for_each(|m| add(p, m, None));
    }
    let others = || gw.providers.iter().filter(|p| p.id != id && usable(p));
    for p in others()
        .filter(|p| able(p, &gw.model_for(p)))
        .take(MAX_OTHER_PROVIDERS)
    {
        add(p, &gw.model_for(p), None);
    }
    // Somebody should be able to look at a picture.
    if !entries.iter().any(|e| e.provider.sees_images()) {
        let eyes = |p: &GatewayProvider| models(p).into_iter().find(|m| Gateway::sees_images(p, m));
        if let Some((p, m)) = main
            .into_iter()
            .chain(others())
            .find_map(|p| Some((p, eyes(p)?)))
        {
            if let Ok(provider) = provider::from_gateway_with_key(p, &m, gateway::key(dir, p)) {
                entries.push(Entry {
                    label: format!("{}:{m}", p.id),
                    provider_id: p.id.clone(),
                    key: 1,
                    provider,
                });
            }
        }
    }
    if entries.len() == 1 {
        return primary;
    }
    Arc::new(Failover::new(entries))
}

#[cfg(test)]
mod tests {
    use super::super::provider::{Effort, Image, Msg, Scripted};
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn entry(label: &str, provider_id: &str, provider: Arc<dyn Provider>) -> Entry {
        Entry {
            label: label.into(),
            provider_id: provider_id.into(),
            key: 1,
            provider,
        }
    }

    /// Fails with this error every time, after saying something first if it streams.
    struct Fails(&'static str, &'static str, AtomicUsize);
    #[async_trait]
    impl Provider for Fails {
        fn name(&self) -> &str {
            self.0
        }
        async fn complete(&self, _req: &Request<'_>) -> Result<Response> {
            self.2.fetch_add(1, Ordering::SeqCst);
            anyhow::bail!("{}", self.1)
        }
        async fn stream_complete(
            &self,
            req: &Request<'_>,
            on_delta: &(dyn for<'d> Fn(&'d str) + Send + Sync),
        ) -> Result<Response> {
            on_delta("from ba");
            self.complete(req).await
        }
    }
    fn fails(name: &'static str, error: &'static str) -> Arc<Fails> {
        Arc::new(Fails(name, error, AtomicUsize::new(0)))
    }

    fn req_with(msgs: &[Msg]) -> Request<'_> {
        Request {
            system: "",
            messages: msgs,
            tools: &[],
            max_tokens: 10,
            effort: Effort::Low,
            agent_model: false,
        }
    }

    #[test]
    fn classifies_what_another_one_could_fix() {
        for (said, why) in [
            ("HTTP 429 Too Many Requests", Some(Why::RateLimit)),
            ("insufficient_quota", Some(Why::Quota)),
            ("401 invalid api key", Some(Why::BadKey)),
            ("503 Service Unavailable", Some(Why::Down)),
            ("400 messages: field required", None),
            ("stopped by the user", None),
            ("Google Gemini API error 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details. Please retry in 35.2s.", Some(Why::RateLimit)),
            ("Google Gemini API error 429 Too Many Requests: Quota exceeded for quotaId GenerateRequestsPerDayPerProjectPerModel-FreeTier. Please retry in 35s.", Some(Why::Quota)),
            ("OpenAI API error 429 Too Many Requests: You exceeded your current quota, please check your plan and billing details.", Some(Why::Quota)),
            ("Google Gemini API error 400 Bad Request: API key not valid. Please pass a valid API key.", Some(Why::BadKey)),
            ("Anthropic API error 400 Bad Request: Your credit balance is too low to access the Anthropic API.", Some(Why::Quota)),
            ("OpenAI API error 403 Forbidden: Project `p` does not have access to model `gpt-x`", Some(Why::BadModel)),
            ("DeepSeek API error 402 Payment Required: Insufficient Balance", Some(Why::Quota)),
            ("DeepSeek API error 400 Bad Request: Model Not Exist", Some(Why::BadModel)),
            ("OpenRouter API error 404 Not Found: No endpoints found that support tool use", Some(Why::Unfit)),
            ("Groq API error 400 Bad Request: This model's maximum context length is 8192 tokens", Some(Why::Unfit)),
            ("Groq API error 413 Payload Too Large: Request too large for model", Some(Why::Unfit)),
            ("Mistral API error 400 Bad Request: messages took 4290 ms, field 503 missing", None),
            ("calling Anthropic: error sending request for url (https://api.anthropic.com/v1/messages)", Some(Why::Network)),
            ("NVIDIA NIM: timed out, the answer stopped coming", Some(Why::Network)),
            ("OpenAI API error: The server had an error while processing your request", Some(Why::Down)),
        ] {
            assert_eq!(classify(said), why, "{said}");
        }
        assert!(passing("every configured model failed — a: A API error 401 Unauthorized: no | b: B API error 503 Service Unavailable: busy"));
        assert!(!passing("every configured model failed — a: A API error 401 Unauthorized: no | b: B API error 404 Not Found: no"));
    }

    #[tokio::test]
    async fn falls_over_on_rate_limit_but_not_on_bad_request() {
        let msgs = [Msg::user_text("hi")];
        let backup = || Scripted::new(|_, _| Scripted::text("from backup"));
        let chain = Failover::new(vec![
            entry("t-main-429", "a", fails("a", "429 rate limit")),
            entry("t-backup", "b", backup()),
        ]);
        assert_eq!(
            chain.complete(&req_with(&msgs)).await.unwrap().text(),
            "from backup"
        );
        assert!(is_resting("t-main-429"));

        let never = fails("b", "should not be called");
        let chain = Failover::new(vec![
            entry(
                "t-main-400",
                "a",
                fails("a", "400 bad request: tools.0 invalid"),
            ),
            entry("t-never", "b", never.clone()),
        ]);
        let err = chain
            .complete(&req_with(&msgs))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("400") && never.2.load(Ordering::SeqCst) == 0,
            "request errors are returned as they are: {err}"
        );

        // A stand-in that cannot read the request is passed over, and everybody is heard at the end.
        let chain = Failover::new(vec![
            entry("t-main-503", "a", fails("a", "503 busy")),
            entry("t-odd", "b", fails("b", "400 tools.0 invalid")),
            entry("t-last", "c", backup()),
        ]);
        assert_eq!(
            chain.complete(&req_with(&msgs)).await.unwrap().text(),
            "from backup"
        );
        let chain = Failover::new(vec![
            entry("t-one", "a", fails("a", "503 busy")),
            entry("t-two", "b", fails("b", "404 not found")),
        ]);
        let err = chain
            .complete(&req_with(&msgs))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("t-one: 503") && err.contains("t-two: 404") && passing(&err),
            "{err}"
        );
    }

    #[tokio::test]
    async fn a_key_that_is_refused_is_not_tried_with_other_models() {
        let msgs = [Msg::user_text("hi")];
        let (same_key, other_key) = (
            fails("a", "401 invalid api key"),
            fails("a", "404 not found"),
        );
        let chain = Failover::new(vec![
            entry("t-key-1", "a", fails("a", "401 invalid api key")),
            entry("t-key-1-other-model", "a", same_key.clone()),
            Entry {
                key: 2,
                ..entry("t-key-2", "a", other_key.clone())
            },
        ]);
        assert!(chain.complete(&req_with(&msgs)).await.is_err());
        assert_eq!(
            (
                same_key.2.load(Ordering::SeqCst),
                other_key.2.load(Ordering::SeqCst)
            ),
            (0, 1)
        );
    }

    /// Says whether it was shown the picture. `pretends`: it turns out to be blind when shown one.
    struct Eyes {
        sees: AtomicBool,
        pretends: bool,
    }
    #[async_trait]
    impl Provider for Eyes {
        fn name(&self) -> &str {
            "eyes"
        }
        fn sees_images(&self) -> bool {
            self.sees.load(Ordering::SeqCst)
        }
        async fn complete(&self, req: &Request<'_>) -> Result<Response> {
            if self.pretends && has_picture(req) {
                self.sees.store(false, Ordering::SeqCst);
            }
            Ok(Scripted::text(if self.sees_images() {
                "I see it"
            } else {
                "I can't see"
            }))
        }
    }

    #[tokio::test]
    async fn a_picture_goes_to_those_who_see_it() {
        let eyes = |sees: bool, pretends: bool| {
            Arc::new(Eyes {
                sees: AtomicBool::new(sees),
                pretends,
            })
        };
        let words = [Msg::user_text("hi")];
        let mut picture = [Msg::user_text("what is this?")];
        picture[0].blocks.push(Block::Image(Image {
            media_type: "image/png".into(),
            data_b64: "AA".into(),
        }));

        let chain = || {
            Failover::new(vec![
                entry("t-blind", "a", eyes(false, false)),
                entry("t-seeing", "b", eyes(true, false)),
            ])
        };
        assert_eq!(
            chain().complete(&req_with(&words)).await.unwrap().text(),
            "I can't see",
            "words go to the one that was chosen"
        );
        assert_eq!(
            chain().complete(&req_with(&picture)).await.unwrap().text(),
            "I see it"
        );
        assert!(chain().sees_images());

        for stream in [false, true] {
            let chain = Failover::new(vec![
                entry("t-pretender", "a", eyes(true, true)),
                entry("t-seeing-2", "b", eyes(true, false)),
            ]);
            let heard = Mutex::new(String::new());
            let req = req_with(&picture);
            let r = if stream {
                chain
                    .stream_complete(&req, &|t: &str| heard.lock().unwrap().push_str(t))
                    .await
            } else {
                chain.complete(&req).await
            };
            assert_eq!(r.unwrap().text(), "I see it");
            assert_eq!(
                heard.into_inner().unwrap(),
                if stream { "I see it" } else { "" },
                "only the answer that counts is heard"
            );
        }

        // Pictures fail there, words do not.
        let chain = Failover::new(vec![
            entry(
                "t-screening",
                "a",
                fails("a", "503 content safety screening is unavailable"),
            ),
            entry("t-seeing-3", "b", eyes(true, false)),
        ]);
        assert_eq!(
            chain.complete(&req_with(&picture)).await.unwrap().text(),
            "I see it"
        );
        assert!(chain.entries[0].resting(true) && !chain.entries[0].resting(false));
    }

    #[tokio::test]
    async fn a_broken_stream_is_not_repeated_from_the_start() {
        let msgs = [Msg::user_text("hi")];
        for (label, answer, want) in [
            ("t-broken-1", "from backup", "from backup"),
            ("t-broken-2", "another answer", "from ba\n\nanother answer"),
        ] {
            let backup = Scripted::new(move |_, _| Scripted::text(answer));
            let chain = Failover::new(vec![
                entry(
                    label,
                    "a",
                    fails("a", "connection lost in the middle of the answer"),
                ),
                entry("t-backup-s", "b", backup),
            ]);
            let heard = Mutex::new(String::new());
            chain
                .stream_complete(&req_with(&msgs), &|t: &str| {
                    heard.lock().unwrap().push_str(t)
                })
                .await
                .unwrap();
            assert_eq!(heard.into_inner().unwrap(), want);
        }
    }
}
