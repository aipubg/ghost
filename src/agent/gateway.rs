//! Model gateway: which provider and model Ghost talks to, kept outside the
//! code in %APPDATA%\Ghost\gateway.json so any service can be added or switched
//! without a rebuild. Keys stay in the DPAPI vault under the provider id (or the
//! provider's environment variable); this file never holds a secret.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use super::ghost_claw::ModelCatalog;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Any OpenAI-compatible `/chat/completions` endpoint. An Ollama server is one too;
    /// earlier versions wrote it down as a kind of its own.
    #[serde(alias = "ollama")]
    Openai,
    /// Anthropic Messages API.
    Anthropic,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GatewayProvider {
    pub id: String,
    pub label: String,
    pub kind: Kind,
    /// Base URL including the API version path, e.g. `https://api.deepseek.com/v1`.
    pub base_url: String,
    /// Environment variable checked before the vault entry named `id`.
    #[serde(default)]
    pub key_env: String,
    #[serde(default)]
    pub needs_key: bool,
    /// Model used when none is chosen.
    pub model: String,
    /// Suggested models for pickers; any model id the service accepts works.
    #[serde(default)]
    pub models: Vec<String>,
    /// Force image input on or off; unset decides from the model name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    /// The longest answer to ask for, in tokens. A service that allows less says so, and is
    /// then asked for less.
    #[serde(default = "default_max_out")]
    pub max_out: u32,
}

/// Models that think first spend part of this on thinking.
fn default_max_out() -> u32 {
    32_000
}

/// What earlier versions wrote as `max_out` for every provider.
const OLD_MAX_OUT: u32 = 8192;

/// The conversational brain: the model the user talks to. It hears the voice,
/// answers, runs quick tools and hands bigger work to routed task workers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Brain {
    /// Provider id. Gemini is the default because it hears audio directly.
    #[serde(default = "default_brain_provider")]
    pub provider: String,
    /// Model id for the brain. Empty: the provider's own model.
    #[serde(default)]
    pub model: String,
}

fn default_brain_provider() -> String {
    "gemini".into()
}

impl Default for Brain {
    fn default() -> Self {
        Self {
            provider: default_brain_provider(),
            model: String::new(),
        }
    }
}

/// One routing rule: work of this kind goes to this provider/model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub kind: String,
    pub provider: String,
    #[serde(default)]
    pub model: String,
}

/// Task kinds the brain can hand to a worker.
pub const TASK_KINDS: &[&str] = &["quick", "research", "software", "team", "deep_research"];

pub fn kind_known(kind: &str) -> bool {
    TASK_KINDS.contains(&kind)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Gateway {
    /// Provider id in use. Empty: pick automatically from available keys.
    #[serde(default)]
    pub active: String,
    /// Model override for the active provider. Empty: the provider's `model`.
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub providers: Vec<GatewayProvider>,
    /// The voice brain. Kept here so one page controls both the brain and workers.
    #[serde(default)]
    pub brain: Brain,
    /// Task routing rules. A kind without a rule is left to the brain's choice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<Route>,
    /// Built-in presets the user deleted; load() does not bring them back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    /// Active slot index (0..=4) for Gemini Live Online Brain API key pool.
    #[serde(default)]
    pub live_api_slot: usize,
}

/// Number of Gemini API key slots in the Live Online Brain API rotation pool.
pub const LIVE_API_SLOTS: usize = 5;

/// Vault entry name for a 0-based Live Online Brain API key slot (0 => "gemini", 1..4 => "gemini_2".."gemini_5").
pub fn live_slot_vault_name(slot_idx: usize) -> &'static str {
    match slot_idx {
        0 => "gemini",
        1 => "gemini_2",
        2 => "gemini_3",
        3 => "gemini_4",
        4 => "gemini_5",
        _ => "gemini",
    }
}

/// Mask an API key for UI display while keeping secret material hidden.
pub fn mask_api_key(key: &str) -> String {
    let chars: Vec<char> = key.trim().chars().collect();
    if chars.len() <= 8 {
        return "••••".into();
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars
        .iter()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{head}••••{tail}")
}

/// Read the trimmed API key for 0-based slot index `slot_idx` (env override supported via GEMINI_API_KEY / GEMINI_API_KEY_N).
pub fn live_slot_key(dir: &Path, slot_idx: usize) -> Option<String> {
    if slot_idx >= LIVE_API_SLOTS {
        return None;
    }
    let name = live_slot_vault_name(slot_idx);
    if let Ok(Some(v)) = super::vault::get(dir, name) {
        let t = v.trim();
        if !t.is_empty() {
            return Some(t.to_owned());
        }
    }
    if slot_idx == 0 {
        for env_name in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
            if let Ok(v) = std::env::var(env_name) {
                let t = v.trim();
                if !t.is_empty() {
                    return Some(t.to_owned());
                }
            }
        }
    } else {
        let env_name = format!("GEMINI_API_KEY_{}", slot_idx + 1);
        if let Ok(v) = std::env::var(&env_name) {
            let t = v.trim();
            if !t.is_empty() {
                return Some(t.to_owned());
            }
        }
    }
    None
}

/// All configured `(0-based slot, key)` entries ordered cyclically starting from the currently active slot.
pub fn live_api_keys_ordered(gw: &Gateway, dir: &Path) -> Vec<(usize, String)> {
    let start = gw.live_api_slot % LIVE_API_SLOTS;
    let mut out = Vec::new();
    for offset in 0..LIVE_API_SLOTS {
        let idx = (start + offset) % LIVE_API_SLOTS;
        if let Some(k) = live_slot_key(dir, idx) {
            out.push((idx, k));
        }
    }
    out
}

/// All configured `(0-based slot, key)` entries in canonical 0..5 order.
pub fn live_api_keys(dir: &Path) -> Vec<(usize, String)> {
    (0..LIVE_API_SLOTS)
        .filter_map(|idx| live_slot_key(dir, idx).map(|k| (idx, k)))
        .collect()
}

/// Effective active 0-based slot index (chooses first configured slot if current slot is empty).
pub fn active_live_slot_idx(gw: &Gateway, dir: &Path) -> usize {
    let cur = gw.live_api_slot % LIVE_API_SLOTS;
    if live_slot_key(dir, cur).is_some() {
        return cur;
    }
    live_api_keys(dir).first().map(|(i, _)| *i).unwrap_or(0)
}

/// Advance (or explicitly set) the active Live Online Brain API slot and persist `gateway.json`.
/// Returns the newly active 0-based slot index.
pub fn rotate_live_api_slot(dir: &Path, explicit_slot_0: Option<usize>) -> Result<usize> {
    let mut gw = Gateway::load(dir)?;
    let configured = live_api_keys(dir);
    let next = match explicit_slot_0 {
        Some(idx) if idx < LIVE_API_SLOTS => {
            if configured.is_empty() || live_slot_key(dir, idx).is_some() {
                idx
            } else {
                configured[0].0
            }
        }
        _ => {
            let cur = gw.live_api_slot % LIVE_API_SLOTS;
            let mut found = cur;
            for offset in 1..=LIVE_API_SLOTS {
                let candidate = (cur + offset) % LIVE_API_SLOTS;
                if live_slot_key(dir, candidate).is_some() {
                    found = candidate;
                    break;
                }
            }
            found
        }
    };
    gw.live_api_slot = next;
    gw.save(dir)?;
    Ok(next)
}

/// Live Online Brain API pool metadata for the Models UI (keys masked, never raw).
pub fn live_api_status_json(gw: &Gateway, dir: &Path) -> serde_json::Value {
    let active_0 = active_live_slot_idx(gw, dir);
    let mut configured_count = 0usize;
    let slots: Vec<serde_json::Value> = (0..LIVE_API_SLOTS)
        .map(|idx| {
            let k = live_slot_key(dir, idx);
            let has_key = k.is_some();
            if has_key {
                configured_count += 1;
            }
            serde_json::json!({
                "slot": idx + 1,
                "vault_name": live_slot_vault_name(idx),
                "required": idx == 0,
                "has_key": has_key,
                "mask": k.as_deref().map(mask_api_key).unwrap_or_default(),
                "active": has_key && idx == active_0,
            })
        })
        .collect();
    serde_json::json!({
        "active_slot": active_0 + 1,
        "configured_count": configured_count,
        "slots": slots,
    })
}

fn p(
    id: &str,
    label: &str,
    kind: Kind,
    base: &str,
    key_env: &str,
    model: &str,
    models: &[&str],
) -> GatewayProvider {
    GatewayProvider {
        id: id.into(),
        label: label.into(),
        kind,
        base_url: base.into(),
        key_env: key_env.into(),
        needs_key: !key_env.is_empty(),
        model: model.into(),
        models: models.iter().map(|m| m.to_string()).collect(),
        vision: None,
        max_out: default_max_out(),
    }
}

/// Built-in presets, each with its usual model first. Users can edit any field or add their
/// own entries in gateway.json.
pub fn presets() -> Vec<GatewayProvider> {
    use Kind::*;
    let preset = |id, label, kind, base, key_env, models: &[&str]| {
        p(id, label, kind, base, key_env, models[0], models)
    };
    vec![
        preset(
            "nvidia",
            "NVIDIA NIM",
            Openai,
            "https://integrate.api.nvidia.com/v1",
            "NVIDIA_API_KEY",
            &[
                super::provider::NVIDIA_DEFAULT_MODEL,
                "nvidia/nemotron-3.5-lightning-30b-a3b",
                "minimaxai/minimax-m3.1-flash",
            ],
        ),
        preset(
            "openai",
            "OpenAI",
            Openai,
            "https://api.openai.com/v1",
            "OPENAI_API_KEY",
            &[
                "gpt-6-luna",
                "gpt-6.1-terra",
                "gpt-6.2-sol",
                "gpt-6.3-astra",
            ],
        ),
        preset(
            "anthropic",
            "Anthropic Claude",
            Anthropic,
            "https://api.anthropic.com",
            "ANTHROPIC_API_KEY",
            &[
                "claude-sonnet-5-5",
                "claude-haiku-5-5",
                "claude-opus-5-5",
                "claude-fable-5-2",
            ],
        ),
        preset(
            "gemini",
            "Google Gemini",
            Openai,
            "https://generativelanguage.googleapis.com/v1beta/openai",
            "GEMINI_API_KEY",
            &[
                "gemini-flash-latest",
                "gemini-4-neon",
                "gemini-4-hydrogen",
                "gemini-3.8-flash",
                "gemini-3.5-flash-lite",
            ],
        ),
        preset(
            "deepseek",
            "DeepSeek",
            Openai,
            "https://api.deepseek.com",
            "DEEPSEEK_API_KEY",
            &["deepseek-flash", "deepseek-v4-pro"],
        ),
        preset(
            "openrouter",
            "OpenRouter",
            Openai,
            "https://openrouter.ai/api/v1",
            "OPENROUTER_API_KEY",
            &[
                "openrouter/auto",
                "anthropic/claude-sonnet-5.5",
                "openai/gpt-6.2-sol",
                "google/gemini-3.8-flash",
                "deepseek/deepseek-v4.1-flash",
            ],
        ),
        preset(
            "grok",
            "xAI Grok",
            Openai,
            "https://api.x.ai/v1",
            "XAI_API_KEY",
            &["grok-4.7"],
        ),
        preset(
            "groq",
            "Groq",
            Openai,
            "https://api.groq.com/openai/v1",
            "GROQ_API_KEY",
            &["openai/gpt-oss-120b", "openai/gpt-oss-20b"],
        ),
        preset(
            "mistral",
            "Mistral",
            Openai,
            "https://api.mistral.ai/v1",
            "MISTRAL_API_KEY",
            &["mistral-large-4-0", "mistral-small-latest"],
        ),
        preset(
            "together",
            "Together AI",
            Openai,
            "https://api.together.xyz/v1",
            "TOGETHER_API_KEY",
            &[
                "MiniMaxAI/MiniMax-M3.1-Flash",
                "deepseek-ai/DeepSeek-V4.1-Flash",
                "zai-org/GLM-5.3-Flash",
                "moonshotai/Kimi-K3.1-Pro",
            ],
        ),
    ]
}

/// What earlier versions wrote for the services they listed: id, address, usual model and
/// models. An entry that still says exactly this is nobody's choice.
const OLD_PRESETS: &[(&str, &str, &str, &[&str])] = &[
    (
        "openai",
        "https://api.openai.com/v1",
        "gpt-4o-mini",
        &["gpt-4o-mini", "gpt-4o", "o4-mini"],
    ),
    (
        "anthropic",
        "https://api.anthropic.com",
        "claude-sonnet-5-5",
        &["claude-sonnet-5-5", "claude-haiku-5-5", "claude-opus-5-5"],
    ),
    (
        "gemini",
        "https://generativelanguage.googleapis.com/v1beta/openai",
        "gemini-2.0-flash",
        &["gemini-2.0-flash", "gemini-2.5-pro"],
    ),
    (
        "deepseek",
        "https://api.deepseek.com/v1",
        "deepseek-chat",
        &["deepseek-chat", "deepseek-reasoner"],
    ),
    (
        "openrouter",
        "https://openrouter.ai/api/v1",
        "openrouter/auto",
        &[
            "openrouter/auto",
            "anthropic/claude-sonnet-5-5",
            "google/gemini-2.5-pro",
            "deepseek/deepseek-chat",
        ],
    ),
    (
        "grok",
        "https://api.x.ai/v1",
        "grok-3",
        &["grok-3", "grok-3-mini"],
    ),
    (
        "groq",
        "https://api.groq.com/openai/v1",
        "llama-3.3-70b-versatile",
        &["llama-3.3-70b-versatile"],
    ),
    (
        "mistral",
        "https://api.mistral.ai/v1",
        "mistral-large-latest",
        &["mistral-large-latest", "mistral-small-latest"],
    ),
    (
        "together",
        "https://api.together.xyz/v1",
        "meta-llama/Llama-3.3-70B-Instruct-Turbo",
        &["meta-llama/Llama-3.3-70B-Instruct-Turbo"],
    ),
    (
        "ollama",
        "http://localhost:11434",
        "llama3.2",
        &["llama3.2", "qwen2.5", "llama3.3"],
    ),
    ("lmstudio", "http://localhost:1234/v1", "local-model", &[]),
];

/// Models their services have switched off: asking for one fails every time. One that is
/// switched off after this was written is found out when it is asked for; see `stand_in`.
const RETIRED_MODELS: &[(&str, &[&str])] = &[
    (
        "nvidia",
        &[
            "deepseek-ai/deepseek-r1",
            "qwen/qwen3-235b-a22b",
            "meta/llama-3.3-70b-instruct",
        ],
    ),
    ("openai", &["o4-mini"]),
    ("gemini", &["gemini-2.0-flash", "gemini-2.0-flash-lite"]),
    ("groq", &["llama-3.3-70b-versatile"]),
    ("together", &["meta-llama/Llama-3.3-70B-Instruct-Turbo"]),
];

pub fn path(dir: &Path) -> PathBuf {
    dir.join("gateway.json")
}

impl Gateway {
    /// The saved gateway with the built-in presets it does not mention. What the user changed
    /// wins; what only an earlier version wrote follows today's presets.
    pub fn load(dir: &Path) -> Result<Self> {
        let file = path(dir);
        let mut gw: Gateway = if file.exists() {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            serde_json::from_str(text.trim_start_matches('\u{feff}'))
                .with_context(|| format!("{} is not valid JSON", file.display()))?
        } else {
            Gateway::default()
        };
        gw.bring_up_to_date();
        Ok(gw)
    }

    fn bring_up_to_date(&mut self) {
        let presets = presets();
        let mut saved = std::mem::take(&mut self.providers);
        for id in saved
            .iter_mut()
            .map(|p| &mut p.id)
            .chain([&mut self.active, &mut self.brain.provider])
        {
            *id = id.trim().to_lowercase();
        }

        // The server behind this one is gone; a saved entry for it could only fail.
        let gone = |id: &str| id == "qwen-local";
        saved.retain(|p| !gone(&p.id));
        self.routes.retain(|r| !gone(&r.provider));
        if gone(&self.active) {
            self.active.clear();
            self.model.clear();
        }
        if gone(&self.brain.provider) {
            self.brain = Brain::default();
        }
        self.removed
            .retain(|id| presets.iter().any(|p| p.id == *id));

        let untouched = |p: &GatewayProvider| {
            OLD_PRESETS.iter().any(|(id, base, model, models)| {
                p.id == *id && p.base_url == *base && p.model == *model && p.models == *models
            })
        };
        for preset in &presets {
            match saved.iter().position(|p| p.id == preset.id) {
                Some(i) => {
                    let mut p = saved.remove(i);
                    if untouched(&p) || p.model.trim().is_empty() {
                        p.base_url = preset.base_url.clone();
                        p.model = preset.model.clone();
                        p.models = preset.models.clone();
                    }
                    self.providers.push(p);
                }
                None if self.removed.contains(&preset.id) => {}
                None => self.providers.push(preset.clone()),
            }
        }
        // Ollama and LM Studio were listed for everybody, installed or not. One that is really
        // in use stays, as an entry of the user's own: its work must not quietly go online.
        let in_use = |id: &str| {
            self.active == id
                || self.brain.provider == id
                || self.routes.iter().any(|r| r.provider == id)
        };
        saved.retain(|p| !untouched(p) || in_use(&p.id));
        self.providers.append(&mut saved);

        for (id, models) in RETIRED_MODELS {
            let Some(preset) = presets.iter().find(|p| p.id == *id) else {
                continue;
            };
            for old in *models {
                self.replace_model(id, old, &preset.model);
            }
        }
        for p in &mut self.providers {
            if p.max_out == OLD_MAX_OUT {
                p.max_out = default_max_out();
            }
            // Ollama speaks the OpenAI format under /v1.
            let base = p.base_url.trim_end_matches('/');
            if base.ends_with(":11434") {
                p.base_url = format!("{base}/v1");
            }
            // Pickers offer what is listed, so whatever is in use is on the list.
            let mut used = vec![&p.model];
            if self.active == p.id {
                used.push(&self.model);
            }
            if self.brain.provider == p.id {
                used.push(&self.brain.model);
            }
            used.extend(
                self.routes
                    .iter()
                    .filter(|r| r.provider == p.id)
                    .map(|r| &r.model),
            );
            for m in used {
                if !m.trim().is_empty() && !p.models.contains(m) {
                    p.models.push(m.clone());
                }
            }
        }
    }

    /// Writes only what differs from the built-in presets, so that a later version's presets
    /// reach everybody who never changed them.
    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let presets = presets();
        let own = Gateway {
            providers: self
                .providers
                .iter()
                .filter(|p| !presets.contains(p))
                .cloned()
                .collect(),
            ..self.clone()
        };
        let file = path(dir);
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(&own)?)?;
        std::fs::rename(&tmp, &file)?;
        Ok(())
    }

    pub fn find(&self, id: &str) -> Option<&GatewayProvider> {
        let id = id.trim().to_lowercase();
        self.providers.iter().find(|p| p.id == id)
    }

    /// `provider:model` taken apart when a provider here is in front of the colon: a model's
    /// own name may have one in it too ("qwen4:8b").
    pub fn split_name<'a>(&self, name: &'a str) -> Option<(&GatewayProvider, &'a str)> {
        let (id, model) = name.trim().split_once(':')?;
        let p = self.find(id)?;
        Some((p, model.trim())).filter(|(_, m)| !m.is_empty())
    }

    /// `provider:model` for a model that is named alone: of the provider in use if it lists
    /// the model, else of the first one that does and can be used. Unlisted, it stays as it is.
    pub fn full_name(&self, dir: &Path, model: &str) -> String {
        let model = model.trim();
        if self.split_name(model).is_some() {
            return model.to_owned();
        }
        let lists = |p: &&GatewayProvider| p.model == model || p.models.iter().any(|m| m == model);
        self.find(&self.active)
            .filter(lists)
            .or_else(|| self.providers.iter().filter(lists).find(|p| ready(dir, p)))
            .map(|p| format!("{}:{model}", p.id))
            .unwrap_or_else(|| model.to_owned())
    }

    /// Switch provider (and optionally model). An empty id returns to automatic choice.
    pub fn select(&mut self, id: &str, model: Option<&str>) -> Result<()> {
        let id = id.trim().to_lowercase();
        if !id.is_empty() && self.find(&id).is_none() {
            let ids: Vec<&str> = self.providers.iter().map(|p| p.id.as_str()).collect();
            bail!("unknown provider {id:?}; known: {}", ids.join(", "));
        }
        self.active = id;
        self.model = model.map(str::trim).unwrap_or_default().to_owned();
        Ok(())
    }

    /// Add (or replace) an OpenAI-compatible provider, e.g. a self-hosted server.
    pub fn upsert_openai(
        &mut self,
        id: &str,
        label: &str,
        base_url: &str,
        model: &str,
        key_env: &str,
    ) {
        let entry = p(
            id,
            if label.is_empty() { id } else { label },
            Kind::Openai,
            base_url,
            key_env,
            model,
            &[model],
        );
        let entry = GatewayProvider {
            needs_key: !key_env.is_empty(),
            ..entry
        };
        match self.providers.iter_mut().find(|x| x.id == id) {
            Some(existing) => *existing = entry,
            None => self.providers.push(entry),
        }
    }

    /// Delete a provider. A deleted built-in preset stays gone until `restore_presets`.
    /// Its vault key is left alone (the Vault page removes keys).
    pub fn remove_provider(&mut self, id: &str) -> Result<()> {
        let id = id.trim().to_lowercase();
        let before = self.providers.len();
        self.providers.retain(|p| p.id != id);
        if self.providers.len() == before {
            bail!("unknown provider {id:?}");
        }
        if presets().iter().any(|p| p.id == id) && !self.removed.contains(&id) {
            self.removed.push(id.clone());
        }
        if self.active == id {
            self.active.clear();
            self.model.clear();
        }
        if self.brain.provider == id {
            self.brain.provider = default_brain_provider();
            self.brain.model.clear();
        }
        self.routes.retain(|r| r.provider != id);
        Ok(())
    }

    /// Bring back every deleted built-in preset.
    pub fn restore_presets(&mut self) {
        self.removed.clear();
        for preset in presets() {
            if !self.providers.iter().any(|p| p.id == preset.id) {
                self.providers.push(preset);
            }
        }
    }

    /// Add a model id to a provider's list (kept in gateway.json).
    pub fn add_model(&mut self, id: &str, model: &str) -> Result<()> {
        let model = model.trim();
        if model.is_empty() || model.len() > 200 {
            bail!("model id is empty or too long");
        }
        let p = self
            .providers
            .iter_mut()
            .find(|p| p.id == id.trim().to_lowercase())
            .context("unknown provider")?;
        if !p.models.iter().any(|m| m == model) {
            p.models.push(model.to_owned());
        }
        Ok(())
    }

    /// Remove a model from a provider's list. The provider keeps at least one model;
    /// when the default goes, the next listed model becomes the default.
    pub fn remove_model(&mut self, id: &str, model: &str) -> Result<()> {
        let id = id.trim().to_lowercase();
        let model = model.trim();
        let p = self
            .providers
            .iter_mut()
            .find(|p| p.id == id)
            .context("unknown provider")?;
        let mut all: Vec<String> = std::iter::once(p.model.clone())
            .chain(p.models.iter().cloned())
            .collect();
        let mut seen = std::collections::HashSet::new();
        all.retain(|m| seen.insert(m.clone()));
        if !all.iter().any(|m| m == model) {
            bail!("{id} has no model {model:?}");
        }
        all.retain(|m| m != model);
        let Some(next) = all.first().cloned() else {
            bail!("{id} needs at least one model")
        };
        p.models.retain(|m| m != model);
        if p.model == model {
            p.model = next.clone();
        }
        if self.active == id && self.model == model {
            self.model.clear();
        }
        if self.brain.provider == id && self.brain.model == model {
            self.brain.model.clear();
        }
        for r in self
            .routes
            .iter_mut()
            .filter(|r| r.provider == id && r.model == model)
        {
            r.model = next.clone();
        }
        Ok(())
    }

    /// `old` is gone for good at this provider: whatever named it names `new` now. Returns
    /// whether anything did.
    pub fn replace_model(&mut self, id: &str, old: &str, new: &str) -> bool {
        let mut changed = false;
        let mut swap = |m: &mut String| {
            if m == old {
                *m = new.to_owned();
                changed = true;
            }
        };
        if self.active == id {
            swap(&mut self.model);
        }
        if self.brain.provider == id {
            swap(&mut self.brain.model);
        }
        self.routes
            .iter_mut()
            .filter(|r| r.provider == id)
            .for_each(|r| swap(&mut r.model));
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == id) {
            swap(&mut p.model);
            p.models.iter_mut().for_each(&mut swap);
            let mut seen = std::collections::HashSet::new();
            p.models.retain(|m| seen.insert(m.clone()));
        }
        changed
    }

    /// Replace a provider's whole model list in one go (the Add-a-provider and
    /// "select models" flows). Blank/over-long/duplicate ids are dropped. The
    /// default model is kept if it is still in the list, else becomes the first
    /// one; an empty list is refused so a provider always keeps a model.
    pub fn set_models(&mut self, id: &str, models: &[String]) -> Result<()> {
        let id = id.trim().to_lowercase();
        let mut clean: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for m in models {
            let m = m.trim();
            if m.is_empty() || m.len() > 200 {
                continue;
            }
            if seen.insert(m.to_owned()) {
                clean.push(m.to_owned());
            }
        }
        if clean.is_empty() {
            bail!("select at least one model");
        }
        let p = self
            .providers
            .iter_mut()
            .find(|p| p.id == id)
            .context("unknown provider")?;
        if !clean.iter().any(|m| m == &p.model) {
            p.model = clean[0].clone();
        }
        p.models = clean;
        Ok(())
    }

    /// The model for `provider`: the override when it is the active one, else its default.
    pub fn model_for(&self, provider: &GatewayProvider) -> String {
        if provider.id == self.active && !self.model.is_empty() {
            self.model.clone()
        } else {
            provider.model.clone()
        }
    }

    /// The brain provider: the saved choice, else Gemini, else the one in use.
    /// An id that no longer exists falls back instead of breaking voice.
    pub fn brain_provider(&self) -> Option<&GatewayProvider> {
        let wanted = self.brain.provider.trim();
        self.find(wanted)
            .or_else(|| self.find("gemini"))
            .or_else(|| self.find(&self.active))
            .or_else(|| self.providers.first())
    }

    /// Model the brain should use. Empty only when there is no brain provider.
    pub fn brain_model(&self) -> String {
        let Some(p) = self.brain_provider() else {
            return String::new();
        };
        let chosen = self.brain.model.trim();
        if !chosen.is_empty() {
            chosen.to_owned()
        } else {
            p.model.clone()
        }
    }

    /// Choose the brain. An empty provider returns to automatic Gemini.
    pub fn set_brain(&mut self, provider: &str, model: Option<&str>) -> Result<()> {
        let id = provider.trim().to_lowercase();
        if !id.is_empty() && self.find(&id).is_none() {
            bail!("unknown brain provider {id:?}");
        }
        let model = model.map(str::trim).unwrap_or("").to_owned();
        if model.len() > 200 {
            bail!("brain model id is too long");
        }
        self.brain.provider = if id.is_empty() {
            default_brain_provider()
        } else {
            id
        };
        self.brain.model = model;
        Ok(())
    }

    /// Route a task kind to a provider. An empty provider removes the rule.
    pub fn set_route(&mut self, kind: &str, provider: &str, model: Option<&str>) -> Result<()> {
        let kind = kind.trim().to_lowercase();
        if !kind_known(&kind) {
            bail!(
                "unknown task kind {kind:?}; known: {}",
                TASK_KINDS.join(", ")
            );
        }
        let id = provider.trim().to_lowercase();
        if id.is_empty() {
            self.routes.retain(|r| r.kind != kind);
            return Ok(());
        }
        let p = self
            .find(&id)
            .with_context(|| format!("unknown provider {id:?}"))?;
        let mut chosen = model.map(str::trim).unwrap_or("").to_owned();
        if chosen.is_empty() {
            chosen = p.model.clone();
        }
        if chosen.len() > 200 {
            bail!("route model id is too long");
        }
        let known = chosen == p.model || p.models.iter().any(|m| m == &chosen);
        if !known && !p.models.is_empty() {
            bail!("{id} does not list model {chosen:?}; add it on the gateway page first");
        }
        match self.routes.iter_mut().find(|r| r.kind == kind) {
            Some(r) => {
                r.provider = id;
                r.model = chosen;
            }
            None => self.routes.push(Route {
                kind,
                provider: id,
                model: chosen,
            }),
        }
        Ok(())
    }

    pub fn route_for(&self, kind: &str) -> Option<&Route> {
        self.routes
            .iter()
            .find(|r| r.kind == kind.trim().to_lowercase())
    }

    /// A server on this computer or in the user's own network: work sent there goes no further.
    pub fn is_local_provider(p: &GatewayProvider) -> bool {
        use std::net::IpAddr;
        let Ok(url) = reqwest::Url::parse(&p.base_url) else {
            return false;
        };
        let host = url
            .host_str()
            .unwrap_or_default()
            .trim_matches(['[', ']'])
            .to_ascii_lowercase();
        match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private(),
            Ok(IpAddr::V6(ip)) => ip.is_loopback(),
            Err(_) => host == "localhost" || host.ends_with(".local") || host.ends_with(".lan"),
        }
    }

    /// Size in billions of parameters, when the name says it ("qwen3-0.6b").
    fn billions(model: &str) -> Option<f64> {
        let m = model.to_ascii_lowercase();
        let b = m.as_bytes();
        (0..b.len())
            .filter(|i| b[*i] == b'b' && b.get(i + 1).is_none_or(|c| !c.is_ascii_alphanumeric()))
            .find_map(|end| {
                let start = m[..end]
                    .rfind(|c: char| !(c.is_ascii_digit() || c == '.'))
                    .map_or(0, |p| p + 1);
                m[start..end].parse().ok()
            })
    }

    /// Whether one of `words` is a word of the model's name: "mini" is one of "gpt-5.4-mini",
    /// but not of "gemini" or "minimax".
    fn named(model: &str, words: &[&str]) -> bool {
        model
            .to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| words.contains(&w))
    }

    /// Whether pictures can be sent to this model: what gateway.json says, else its name,
    /// unless it has turned one down.
    pub fn sees_images(p: &GatewayProvider, model: &str) -> bool {
        p.vision
            .unwrap_or_else(|| super::provider::model_sees_images(model))
            && !super::openai::refused_pictures(&p.base_url, model)
    }

    /// Whether a model can do a job at all. One nothing is known about gets the benefit
    /// of the doubt, except a tiny one for work that needs tools.
    pub fn fits(
        p: &GatewayProvider,
        model: &str,
        capability: &str,
        requires_tools: bool,
        min_context_tokens: usize,
    ) -> bool {
        let known = ModelCatalog.find(model);
        let tools = known.is_some() || Self::billions(model).is_none_or(|b| b >= 1.5);
        let room = known.is_none_or(|e| e.context_window >= min_context_tokens);
        let eyes = !matches!(
            capability.trim().to_ascii_lowercase().as_str(),
            "vision" | "multimodal"
        ) || Self::sees_images(p, model);
        (tools || !requires_tools) && room && eyes
    }

    /// The best ready `(provider, model, reason)` for a job: by capability, context size, cost,
    /// tool support, live pool health and load, and variety between agents.
    #[allow(clippy::too_many_arguments)]
    pub fn route_best_model_with_context(
        &self,
        dir: &Path,
        capability: &str,
        offline_only: bool,
        requires_tools: bool,
        min_context_tokens: usize,
        cost_sensitive: bool,
        avoid_models: &[String],
        rl_priors: &HashMap<String, f64>,
    ) -> Option<(GatewayProvider, String, String)> {
        let cap = capability.trim().to_ascii_lowercase();
        let route_kind = match cap.as_str() {
            "research" | "deep_research" | "web" => "research",
            "coding" | "software" | "engineer" | "programmer" | "code" => "software",
            "reasoning" | "planner" | "architect" | "team" => "team",
            _ => "quick",
        };
        if avoid_models.is_empty() && !cost_sensitive {
            if let Some(r) = self.route_for(route_kind) {
                if let Some(p) = self.find(&r.provider) {
                    if (!offline_only || Self::is_local_provider(p)) && ready(dir, p) {
                        let chosen = if r.model.trim().is_empty() {
                            p.model.clone()
                        } else {
                            r.model.clone()
                        };
                        // The user's choice counts among the models that can do the job.
                        if !chosen.is_empty()
                            && Self::fits(p, &chosen, &cap, requires_tools, min_context_tokens)
                        {
                            return Some((
                                p.clone(),
                                chosen,
                                format!("explicit gateway route ({route_kind})"),
                            ));
                        }
                    }
                }
            }
        }

        let now_ms = chrono::Utc::now().timestamp_millis();
        let pool_snap = super::core_supervisor::MODEL_POOL.snapshot();
        let mut best: Option<(u8, f64, GatewayProvider, String, String)> = None;
        for p in &self.providers {
            if (offline_only && !Self::is_local_provider(p)) || !ready(dir, p) {
                continue;
            }
            let mut candidates: Vec<String> = Vec::new();
            if !p.model.trim().is_empty() {
                candidates.push(p.model.trim().to_owned());
            }
            for m in &p.models {
                if !m.trim().is_empty() && !candidates.iter().any(|x| x == m.trim()) {
                    candidates.push(m.trim().to_owned());
                }
            }
            if candidates.is_empty() {
                continue;
            }
            let up = running(p);

            for m in candidates {
                let ml = m.to_ascii_lowercase();
                let has = |parts: &[&str]| parts.iter().any(|k| ml.contains(k));
                let known = ModelCatalog.find(&m);
                // Nearly every model thinks first now, so that says little. What its maker
                // asks for it, or a name for the large ones, tells the strong ones apart.
                let is_strong = known.is_some_and(|c| c.output_per_m >= 5.0)
                    || Self::named(
                        &m,
                        &["r1", "o3", "o4", "opus", "fable", "pro", "120b", "405b"],
                    )
                    || has(&["reason", "think"]);
                let is_coder = has(&[
                    "coder",
                    "codestral",
                    "devstral",
                    "claude",
                    "deepseek",
                    "qwen",
                    "gpt-4",
                    "gpt-5",
                    "gpt-6",
                    "glm",
                    "kimi",
                    "minimax",
                ]);
                let is_fast = Self::named(
                    &m,
                    &[
                        "flash",
                        "haiku",
                        "mini",
                        "nano",
                        "lite",
                        "luna",
                        "small",
                        "instant",
                        "turbo",
                        "lightning",
                        "8b",
                        "3b",
                    ],
                );

                let mut score = 0.0f64;
                if p.id == self.active {
                    score += 0.5;
                }
                if m == self.model_for(p) {
                    score += if p.id == self.active { 1.1 } else { 0.35 };
                }
                if requires_tools {
                    score += 0.3;
                }

                if let Some(entry) = known {
                    if min_context_tokens > 0 && entry.context_window < min_context_tokens {
                        score -= 3.0;
                    } else if entry.context_window >= 100_000 {
                        score += 0.2;
                    }
                    let blended_cost: f64 = (entry.input_per_m + entry.output_per_m * 2.0) / 3.0;
                    if cost_sensitive {
                        score += (0.8_f64 - (blended_cost / 20.0_f64).min(0.8_f64)).max(0.0_f64);
                    } else if blended_cost > 0.0 {
                        score -= (blended_cost / 100.0_f64).min(0.2_f64);
                    }
                }

                // Live MODEL_POOL health, latency, circuit-breaker cooldown, and load balancing.
                if let Some(ep) = pool_snap
                    .iter()
                    .find(|e| e.provider_id == p.id && e.model == m)
                {
                    if ep.cooldown_until_ms > now_ms {
                        score -= 5.0;
                    }
                    score += (ep.success_rate - 0.5) * 1.4;
                    if ep.avg_latency_ms > 0.0 {
                        let lat_weight = if cap == "fast" || cap == "quick" {
                            2.0
                        } else {
                            1.0
                        };
                        score -= ((ep.avg_latency_ms / 15_000.0).min(0.8)) * lat_weight;
                    }
                    if ep.active_load > 0 {
                        let cap_lim = ep.max_concurrent.max(1);
                        if ep.active_load >= cap_lim {
                            score -= 1.8 + 0.25 * (ep.active_load as f64);
                        } else {
                            score -= 0.35 * (ep.active_load as f64 / cap_lim as f64);
                        }
                    }
                }

                match cap.as_str() {
                    "research" | "deep_research" | "web" => {
                        if p.id == "gemini" || ml.contains("gemini") {
                            score += 2.2;
                        }
                        if has(&["sonar", "perplexity"]) {
                            score += 2.0;
                        }
                        if is_strong {
                            score += 0.7;
                        }
                    }
                    "coding" | "software" | "engineer" | "programmer" | "code" => {
                        if is_coder {
                            score += 1.6;
                        }
                        if p.id == "anthropic" || ml.contains("claude") {
                            score += 0.8;
                        }
                        if is_strong {
                            score += 0.6;
                        }
                    }
                    "reasoning" | "planner" | "architect" | "team" | "reviewer" => {
                        if is_strong {
                            score += 1.8;
                        }
                    }
                    "vision" | "multimodal" => {
                        if Self::sees_images(p, &m) {
                            score += 2.0;
                        }
                    }
                    "fast" | "quick" => {
                        if is_fast {
                            score += 1.4;
                        }
                    }
                    _ => {
                        if is_strong {
                            score += 0.4;
                        }
                        if is_coder {
                            score += 0.3;
                        }
                    }
                }

                let key = format!("{}:{}", p.id, m);
                if avoid_models
                    .iter()
                    .any(|av| av == &key || av == &m || av == &p.id)
                {
                    score -= 4.0;
                }
                if let Some(q) = rl_priors.get(&key) {
                    score += q * 1.2;
                }
                // One that cannot do the job is only a last resort, however well it scores.
                // Nor is one whose server is not running.
                let rank = u8::from(up) * 2
                    + u8::from(Self::fits(p, &m, &cap, requires_tools, min_context_tokens));
                let replace = best
                    .as_ref()
                    .map(|(r, s, ..)| rank > *r || (rank == *r && score > *s))
                    .unwrap_or(true);
                if replace {
                    best = Some((
                        rank,
                        score,
                        p.clone(),
                        m,
                        format!("{cap}, score {score:.2}"),
                    ));
                }
            }
        }

        best.map(|(_, _, p, m, reason)| {
            // Ensure chosen endpoint is registered in MODEL_POOL so telemetry attaches cleanly.
            super::core_supervisor::MODEL_POOL.register(super::core_supervisor::PoolEndpoint {
                provider_id: p.id.clone(),
                model: m.clone(),
                base_url: p.base_url.clone(),
                local: Self::is_local_provider(&p),
                avg_latency_ms: 0.0,
                success_rate: 1.0,
                active_load: 0,
                max_concurrent: 4,
                consecutive_failures: 0,
                cooldown_until_ms: 0,
            });
            (p, m, reason)
        })
    }

    /// Dynamically score and pick the best configured ready `(provider, model, reason)` across
    /// all gateway models, honoring `offline_only`, explicit user `routes`, and continuous RL model priors.
    #[cfg(test)]
    pub fn route_best_model(
        &self,
        dir: &Path,
        capability: &str,
        offline_only: bool,
        rl_priors: &HashMap<String, f64>,
    ) -> Option<(GatewayProvider, String, String)> {
        self.route_best_model_with_context(
            dir,
            capability,
            offline_only,
            false,
            0,
            false,
            &[],
            rl_priors,
        )
    }
}

/// The environment's key comes before the saved one, unless it is plainly cut off and the
/// saved one is whole.
fn better_key(id: &str, env: Option<String>, saved: Option<String>) -> Option<String> {
    let whole = |k: &String| id != "nvidia" || super::provider::valid_nvidia_key(k);
    match (env, saved) {
        (Some(e), Some(s)) if !whole(&e) && whole(&s) => Some(s),
        (e, s) => e.or(s),
    }
}

/// A provider's key: its environment variable first, then the DPAPI vault.
pub fn key(dir: &Path, p: &GatewayProvider) -> Option<String> {
    if p.id == "gemini" {
        let slots = match Gateway::load(dir) {
            Ok(gw) => live_api_keys_ordered(&gw, dir),
            Err(_) => live_api_keys(dir),
        };
        if let Some((_, k)) = slots.into_iter().next() {
            return Some(k);
        }
    }
    let tidy = |k: String| Some(k.trim().to_owned()).filter(|k| !k.is_empty());
    let env = if p.key_env.is_empty() {
        None
    } else {
        std::env::var(&p.key_env).ok().and_then(tidy)
    };
    let saved = super::vault::get(dir, &p.id).ok().flatten().and_then(tidy);
    better_key(&p.id, env, saved)
}

/// Every Google Gemini key Ghost knows, the active live slot first: the live
/// slots, then the Gemini provider's own key. Speech tries them in this order.
pub fn gemini_keys(dir: &Path) -> Vec<String> {
    let mut keys: Vec<String> = match Gateway::load(dir) {
        Ok(gw) => live_api_keys_ordered(&gw, dir),
        Err(_) => live_api_keys(dir),
    }
    .into_iter()
    .map(|(_, k)| k)
    .collect();
    let own = presets()
        .into_iter()
        .find(|p| p.id == "gemini")
        .and_then(|p| {
            let env = std::env::var(&p.key_env)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty());
            env.or_else(|| {
                super::vault::get(dir, &p.id)
                    .ok()
                    .flatten()
                    .map(|k| k.trim().to_owned())
                    .filter(|k| !k.is_empty())
            })
        });
    for k in own.into_iter().chain(
        std::env::var("GOOGLE_API_KEY")
            .ok()
            .map(|v| v.trim().to_owned()),
    ) {
        if !k.is_empty() && !keys.contains(&k) {
            keys.push(k);
        }
    }
    keys
}

/// Whether a provider can be used now (local providers need no key).
pub fn ready(dir: &Path, p: &GatewayProvider) -> bool {
    // Anthropic takes a token from the environment in place of a key.
    let token = || {
        p.id == "anthropic"
            && std::env::var("ANTHROPIC_AUTH_TOKEN").is_ok_and(|t| !t.trim().is_empty())
    };
    !p.needs_key || key(dir, p).is_some() || token()
}

/// Whether the server of a provider on this computer is running (a cloud one counts as
/// running). Offering work to one that is not only costs a failed call every time.
pub fn running(p: &GatewayProvider) -> bool {
    use std::net::ToSocketAddrs;
    use std::time::{Duration, Instant};
    static SEEN: OnceLock<Mutex<HashMap<String, (Instant, bool)>>> = OnceLock::new();
    let Ok(url) = reqwest::Url::parse(&p.base_url) else {
        return true;
    };
    let host = url
        .host_str()
        .unwrap_or("")
        .trim_matches(['[', ']'])
        .to_owned();
    if !matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") {
        return true;
    }
    let addr = format!(
        "{}:{}",
        if host == "::1" { "[::1]" } else { &host },
        url.port_or_known_default().unwrap_or(80)
    );
    let seen = SEEN.get_or_init(Default::default);
    if let Some((at, up)) = seen.lock().unwrap_or_else(|p| p.into_inner()).get(&addr) {
        if at.elapsed() < Duration::from_secs(20) {
            return *up;
        }
    }
    let up = addr
        .to_socket_addrs()
        .map(|mut all| {
            all.any(|a| {
                std::net::TcpStream::connect_timeout(&a, Duration::from_millis(250)).is_ok()
            })
        })
        .unwrap_or(false);
    seen.lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(addr, (Instant::now(), up));
    up
}

/// A change to the gateway asked for from the UI.
#[derive(Clone, Debug)]
pub enum Op {
    Use {
        provider: String,
        model: Option<String>,
    },
    Remove {
        provider: String,
    },
    AddModel {
        provider: String,
        model: String,
    },
    RemoveModel {
        provider: String,
        model: String,
    },
    UseBrain {
        provider: String,
        model: Option<String>,
    },
    Route {
        kind: String,
        provider: String,
        model: Option<String>,
    },
    Restore,
}

impl Gateway {
    pub fn apply(&mut self, op: &Op) -> Result<()> {
        match op {
            Op::Use { provider, model } => self.select(provider, model.as_deref()),
            Op::Remove { provider } => self.remove_provider(provider),
            Op::AddModel { provider, model } => self.add_model(provider, model),
            Op::RemoveModel { provider, model } => self.remove_model(provider, model),
            Op::UseBrain { provider, model } => self.set_brain(provider, model.as_deref()),
            Op::Route {
                kind,
                provider,
                model,
            } => self.set_route(kind, provider, model.as_deref()),
            Op::Restore => {
                self.restore_presets();
                Ok(())
            }
        }
    }
}

/// Gateway state for the UI: providers, the active choice, the brain and routing.
/// Whether each provider has a key is included; key values never appear.
pub fn status_json(gw: &Gateway, dir: &Path) -> serde_json::Value {
    let saved = super::vault::names(dir).unwrap_or_default();
    let providers: Vec<serde_json::Value> = gw.providers.iter().map(|p| {
        let env_key = !p.key_env.is_empty() && std::env::var(&p.key_env).map(|v| !v.trim().is_empty()).unwrap_or(false);
        serde_json::json!({
            "id": p.id, "label": p.label, "kind": p.kind, "base_url": p.base_url, "key_env": p.key_env,
            "needs_key": p.needs_key, "has_key": !p.needs_key || env_key || saved.contains(&p.id) || key(dir, p).is_some(),
            "model": gw.model_for(p), "models": p.models,
            "builtin": presets().iter().any(|q| q.id == p.id),
        })
    }).collect();
    let brain = gw.brain_provider().map(|p| {
        let id = p.id.clone();
        serde_json::json!({
            "provider": id,
            "label": p.label,
            "model": gw.brain_model(),
            "has_key": ready(dir, p),
            // Gemini hears audio directly; other brains use the speech-to-text path.
            "choices": gw.providers.iter().map(|q| q.id.clone()).collect::<Vec<_>>(),
        })
    }).unwrap_or_else(|| serde_json::json!({ "provider": "", "label": "", "model": "", "has_key": false, "choices": [] }));
    for p in &gw.providers {
        if ready(dir, p) {
            super::core_supervisor::MODEL_POOL.register(super::core_supervisor::PoolEndpoint {
                provider_id: p.id.clone(),
                model: gw.model_for(p),
                base_url: p.base_url.clone(),
                local: Gateway::is_local_provider(p),
                avg_latency_ms: 0.0,
                success_rate: 1.0,
                active_load: 0,
                max_concurrent: 4,
                consecutive_failures: 0,
                cooldown_until_ms: 0,
            });
        }
    }
    serde_json::json!({
        "active": gw.active, "model": gw.model, "providers": providers,
        "brain": brain, "routes": gw.routes, "kinds": TASK_KINDS,
        "removed": gw.removed,
        "live_api": live_api_status_json(gw, dir),
        "model_pool": super::core_supervisor::MODEL_POOL.snapshot()
    })
}

/// The models a provider really offers right now (asks its API).
pub async fn remote_models(dir: &Path, id: &str) -> Result<Vec<String>> {
    let gw = Gateway::load(dir)?;
    let p = gw
        .find(id)
        .with_context(|| format!("unknown provider {id}"))?
        .clone();
    let key = key(dir, &p);
    if p.needs_key && key.is_none() {
        bail!("add a key for {} first", p.label);
    }
    remote_models_raw(p.kind, &p.base_url, key.as_deref(), &p.label).await
}

/// Ask an endpoint for its real model list, given only a URL and key — no saved
/// provider needed. This is what the Add-a-provider dialog probes before the
/// provider exists in gateway.json or its key is in the vault.
pub async fn remote_models_raw(
    kind: Kind,
    base_url: &str,
    key: Option<&str>,
    label: &str,
) -> Result<Vec<String>> {
    let base_url = base_url.trim();
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        bail!("base URL must start with http:// or https://");
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let base = base_url.trim_end_matches('/');
    let req = match kind {
        Kind::Anthropic => client
            .get(format!("{base}/v1/models?limit=1000"))
            .header("x-api-key", key.unwrap_or_default())
            .header("anthropic-version", "2023-06-01"),
        Kind::Openai => {
            let r = client.get(format!("{base}/models"));
            match key {
                Some(k) if !k.is_empty() => r.bearer_auth(k),
                _ => r,
            }
        }
    };
    let resp = req
        .send()
        .await
        .with_context(|| format!("cannot reach {label}"))?;
    let status = resp.status();
    let bytes = resp
        .bytes()
        .await
        .with_context(|| format!("{label} broke off its answer"))?;
    let v: Option<serde_json::Value> = serde_json::from_slice(&bytes).ok();
    if !status.is_success() {
        let said = v.unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned().into());
        bail!(
            "{label} answered {status}: {}",
            super::provider::error_text(&said)
        );
    }
    let v = v.with_context(|| format!("{label} sent no model list; is the address right?"))?;
    // Under `data`, under `models`, or as the bare list (Together).
    let list = v["data"]
        .as_array()
        .or(v["models"].as_array())
        .or(v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut ids: Vec<String> = list
        .iter()
        .filter_map(|m| {
            m["id"]
                .as_str()
                .or(m["name"].as_str())
                .or(m["model"].as_str())
        })
        .map(|s| s.trim_start_matches("models/").to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    ids.sort();
    ids.dedup();
    ids.truncate(1000);
    Ok(ids)
}

/// Models found to be gone since Ghost started, after their service's address, and what is
/// asked for instead.
fn stand_ins() -> &'static Mutex<HashMap<String, String>> {
    static S: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn at_service(base_url: &str, model: &str) -> String {
    format!("{} {model}", base_url.trim().trim_end_matches('/'))
}

/// The model to ask for when `model` was chosen: itself, or what has taken its place.
pub fn current_model(base_url: &str, model: &str) -> String {
    let known = stand_ins().lock().unwrap_or_else(|p| p.into_inner());
    let mut now = model.to_owned();
    // What took its place may be gone by now, too.
    for _ in 0..8 {
        match known.get(&at_service(base_url, &now)) {
            Some(next) => now = next.clone(),
            None => break,
        }
    }
    now
}

/// What to ask for instead of `gone`, a model its provider says it no longer has: the nearest
/// one on the provider's own list, else the usual one. The choice is saved, so that the next
/// request asks for it at once. None when nothing fits, or when `gone` is still on the list:
/// then the trouble is another one, such as a key without access to it.
pub async fn stand_in(
    id: &str,
    kind: Kind,
    base_url: &str,
    key: Option<&str>,
    gone: &str,
) -> Option<String> {
    let list = match remote_models_raw(kind, base_url, key, id).await {
        Ok(list) => list,
        Err(e) => {
            tracing::warn!(
                "{id} says it has no model {gone}, and its list of models cannot be read: {e:#}"
            );
            return None;
        }
    };
    let usual = presets().into_iter().find(|p| p.id == id).map(|p| p.model);
    let new = nearest_model(gone, &list, usual.as_deref())?;
    tracing::warn!("{id} no longer has the model {gone}; using {new} from now on");
    stand_ins()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(at_service(base_url, gone), new.clone());
    let dir = crate::config::Config::dir();
    let saved = Gateway::load(&dir).and_then(|mut gw| {
        if gw.replace_model(id, gone, &new) {
            gw.save(&dir)?;
        }
        Ok(())
    });
    if let Err(e) = saved {
        tracing::warn!("gateway: {e:#}");
    }
    Some(new)
}

/// What a model's name says: "claude-opus-4-1-20250805" is claude and opus, version 4.1.
#[derive(Default)]
struct Name {
    words: Vec<String>,
    latest: bool,
    /// Thousandths, so that it can be compared: 4.1 is 4100.
    version: u64,
    date: u64,
}

fn read_name(model: &str) -> Name {
    let name = model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase();
    let mut n = Name::default();
    // A whole number that the next one may complete: the 4 of "4-1".
    let mut whole: Option<String> = None;
    for piece in name.split(['-', '_', ':', ' ']).filter(|p| !p.is_empty()) {
        let number: String = piece
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let before = piece
            .split(|c: char| c.is_ascii_digit())
            .next()
            .unwrap_or_default();
        if piece == "latest" {
            n.latest = true;
            continue;
        }
        // "120b", "a12b" and "1t" are sizes.
        let size = !number.is_empty()
            && before.len() <= 1
            && piece.ends_with(['b', 't'])
            && piece.len() == before.len() + number.len() + 1;
        if size {
            continue;
        }
        if before.len() > 1 {
            n.words.push(before.to_owned());
        }
        if number.is_empty() {
            whole = None;
            continue;
        }
        match (number.parse::<f64>(), &whole) {
            (Ok(v), _) if v >= 1000.0 && !number.contains('.') => n.date = v as u64,
            (Ok(v), Some(major)) if before.is_empty() && v < 100.0 => {
                n.version = format!("{major}.{number}")
                    .parse::<f64>()
                    .map_or(n.version, |v| (v * 1000.0).round() as u64);
                whole = None;
            }
            (Ok(v), _) if n.version == 0 => {
                n.version = (v * 1000.0).round() as u64;
                whole = (!number.contains('.')).then_some(number);
            }
            _ => {}
        }
    }
    n
}

/// The model on `list` that comes nearest to `gone`: all of its words if possible, the newest
/// of those; else the provider's usual one; else the best of the same family.
fn nearest_model(gone: &str, list: &[String], usual: Option<&str>) -> Option<String> {
    // These carry the family's name too, but they answer no chat.
    const OTHER_WORK: &[&str] = &[
        "embed",
        "embedding",
        "embeddings",
        "tts",
        "audio",
        "live",
        "realtime",
        "transcribe",
        "whisper",
        "image",
        "images",
        "imagen",
        "video",
        "veo",
        "music",
        "moderation",
        "guard",
        "safeguard",
        "rerank",
        "reranker",
        "robotics",
        "ocr",
        "aqa",
        "banana",
        "translate",
        "batch",
        "search",
        "computer",
    ];
    if list.iter().any(|m| m.eq_ignore_ascii_case(gone)) {
        return None;
    }
    let old = read_name(gone);
    let usual = usual.and_then(|u| list.iter().find(|m| *m == u));
    let best = old.words.first().and_then(|family| {
        list.iter()
            .map(|m| (m, read_name(m)))
            .filter(|(_, n)| n.words.contains(family))
            .filter(|(_, n)| {
                !n.words
                    .iter()
                    .any(|w| OTHER_WORK.contains(&w.as_str()) && !old.words.contains(w))
            })
            .map(|(m, n)| {
                let shared = old.words.iter().filter(|w| n.words.contains(w)).count();
                let extra = n.words.iter().filter(|w| !old.words.contains(w)).count();
                (
                    shared,
                    std::cmp::Reverse(extra),
                    n.latest,
                    n.version,
                    n.date,
                    std::cmp::Reverse(m.len()),
                    m,
                )
            })
            .max()
    });
    match best {
        Some((shared, .., m)) if shared == old.words.len() => Some(m.clone()),
        Some((.., m)) => Some(usual.unwrap_or(m).clone()),
        None => usual.cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live: `cargo test live_models -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_models() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for id in ["nvidia", "gemini"] {
            match rt.block_on(remote_models(&crate::config::Config::dir(), id)) {
                Ok(m) => println!(
                    "{id}: {} models, e.g. {}",
                    m.len(),
                    m.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
                ),
                Err(e) => println!("{id}: {e:#}"),
            }
        }
    }

    #[test]
    fn a_model_can_be_named_with_its_provider() {
        let dir = std::env::temp_dir().join(format!("ghost-gw-name-{}", uuid::Uuid::new_v4()));
        super::super::vault::set(&dir, "deepseek", "sk-made-up-key").unwrap();
        let mut gw = Gateway {
            providers: presets(),
            ..Default::default()
        };
        gw.select("nvidia", None).unwrap();
        let (p, m) = gw.split_name(" Gemini:gemini-flash-latest ").unwrap();
        assert_eq!((p.id.as_str(), m), ("gemini", "gemini-flash-latest"));
        assert!(
            gw.split_name("qwen4:8b").is_none(),
            "the colon is the model's own"
        );
        assert!(gw.split_name("gemini:").is_none() && gw.split_name("deepseek-flash").is_none());

        let own = gw.find("nvidia").unwrap().model.clone();
        assert_eq!(gw.full_name(&dir, &own), format!("nvidia:{own}"));
        assert_eq!(
            gw.full_name(&dir, "deepseek-flash"),
            "deepseek:deepseek-flash",
            "the provider that lists it"
        );
        assert_eq!(gw.full_name(&dir, "deepseek:other"), "deepseek:other");
        assert_eq!(gw.full_name(&dir, "never-heard-of"), "never-heard-of");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn presets_are_unique_complete_and_online() {
        let all = presets();
        for (i, p) in all.iter().enumerate() {
            assert!(
                all[i + 1..].iter().all(|q| q.id != p.id),
                "duplicate {}",
                p.id
            );
            assert!(
                p.base_url.starts_with("https://") && !Gateway::is_local_provider(p),
                "{}",
                p.id
            );
            assert!(p.needs_key && !p.key_env.is_empty(), "{}", p.id);
            assert_eq!(
                p.models.first(),
                Some(&p.model),
                "{}: the default comes first",
                p.id
            );
            let gone = |m: &String| {
                RETIRED_MODELS
                    .iter()
                    .any(|(id, old)| *id == p.id && old.contains(&m.as_str()))
            };
            assert!(
                !p.models.iter().any(gone),
                "{} offers a retired model",
                p.id
            );
        }
        for id in [
            "nvidia",
            "openai",
            "anthropic",
            "gemini",
            "deepseek",
            "openrouter",
            "grok",
        ] {
            assert!(all.iter().any(|p| p.id == id), "missing {id}");
        }
    }

    #[test]
    fn select_save_and_reload_keep_user_edits() {
        let dir = std::env::temp_dir().join(format!("ghost-gw-{}", uuid::Uuid::new_v4()));
        let mut gw = Gateway::load(&dir).unwrap();
        assert!(gw.active.is_empty());
        assert!(gw.select("nope", None).is_err());
        gw.select("DeepSeek", Some("deepseek-v4-pro")).unwrap();
        gw.providers
            .iter_mut()
            .find(|p| p.id == "groq")
            .unwrap()
            .model = "my-model".into();
        gw.providers.push(p(
            "mine",
            "My server",
            Kind::Openai,
            "http://10.0.0.2:8000/v1",
            "",
            "x",
            &[],
        ));
        gw.save(&dir).unwrap();

        let back = Gateway::load(&dir).unwrap();
        assert_eq!(back.active, "deepseek");
        assert_eq!(
            back.model_for(back.find("deepseek").unwrap()),
            "deepseek-v4-pro"
        );
        let usual = presets()
            .into_iter()
            .find(|p| p.id == "openai")
            .unwrap()
            .model;
        assert_eq!(back.model_for(back.find("openai").unwrap()), usual);
        assert_eq!(back.find("groq").unwrap().model, "my-model");
        assert!(back.find("mine").is_some());
        assert_eq!(back.providers.len(), presets().len() + 1);
        // Only what the user changed is written down, so newer presets reach everybody else.
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path(&dir)).unwrap()).unwrap();
        let written: Vec<&str> = file["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap())
            .collect();
        assert_eq!(written, ["groq", "mine"]);
        assert_eq!(
            back.providers.last().unwrap().id,
            "mine",
            "the user's own come after the built-in ones"
        );
        let mut gw = back;
        gw.remove_provider("grok").unwrap();
        gw.remove_provider("deepseek").unwrap();
        assert!(
            gw.active.is_empty(),
            "deleting the active provider returns to automatic"
        );
        gw.add_model("openai", "gpt-x").unwrap();
        gw.remove_model("openai", &usual).unwrap();
        assert_ne!(gw.find("openai").unwrap().model, usual);
        assert!(gw.remove_model("mine", "x").is_err(), "last model stays");
        gw.save(&dir).unwrap();
        let back = Gateway::load(&dir).unwrap();
        assert!(
            back.find("grok").is_none() && back.find("deepseek").is_none(),
            "deleted presets stay deleted"
        );
        assert!(back
            .find("openai")
            .unwrap()
            .models
            .contains(&"gpt-x".to_string()));
        let mut gw = back;
        gw.restore_presets();
        assert!(gw.find("grok").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A gateway.json as an earlier Ghost wrote it: every preset of its day, word for word.
    #[test]
    fn a_file_from_an_earlier_version_gets_todays_models() {
        let dir = std::env::temp_dir().join(format!("ghost-gw-old-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let preset = |id: &str| presets().into_iter().find(|p| p.id == id);
        let old = |id: &str, kind: &str, base: &str, models: &[&str]| {
            let (label, env) = preset(id).map_or(("Local".to_owned(), String::new()), |p| {
                (p.label, p.key_env)
            });
            serde_json::json!({ "id": id, "label": label, "kind": kind, "base_url": base, "needs_key": !env.is_empty(),
                "key_env": env, "model": models[0], "models": models, "max_out": 8192 })
        };
        let json = serde_json::json!({
            "active": "gemini", "model": "gemini-2.0-flash",
            "brain": { "provider": "gemini", "model": "gemini-2.0-flash" },
            "routes": [{ "kind": "quick", "provider": "groq", "model": "llama-3.3-70b-versatile" }],
            "removed": ["lmstudio", "grok"],
            "providers": [
                old("gemini", "openai", "https://generativelanguage.googleapis.com/v1beta/openai", &["gemini-2.0-flash", "gemini-2.5-pro"]),
                old("deepseek", "openai", "https://api.deepseek.com/v1", &["deepseek-chat", "deepseek-reasoner"]),
                old("groq", "openai", "https://api.groq.com/openai/v1", &["llama-3.3-70b-versatile", "my-own-pick"]),
                old("ollama", "ollama", "http://localhost:11434", &["llama3.2", "qwen2.5", "llama3.3"]),
                old("qwen-local", "openai", "http://127.0.0.1:8080/v1", &["qwen3-0.6b"]),
            ]
        });
        std::fs::write(path(&dir), json.to_string()).unwrap();
        let gw = Gateway::load(&dir).unwrap();
        let preset = |id: &str| preset(id).unwrap();
        for id in ["gemini", "deepseek"] {
            assert_eq!(gw.find(id), Some(&preset(id)), "{id} was never edited");
        }
        let usual = preset("gemini").model;
        assert_eq!(
            (gw.model.as_str(), gw.brain.model.as_str()),
            (usual.as_str(), usual.as_str())
        );
        let groq = gw.find("groq").unwrap();
        assert_eq!(groq.model, preset("groq").model);
        assert!(
            groq.models.contains(&"my-own-pick".to_owned())
                && !groq.models.contains(&"llama-3.3-70b-versatile".to_owned())
        );
        assert_eq!(gw.routes[0].model, preset("groq").model);
        assert!(
            gw.find("ollama").is_none() && gw.find("qwen-local").is_none(),
            "nothing local is left over"
        );
        assert_eq!(gw.removed, ["grok"]);

        // A local server somebody really works with stays, and is asked the way it answers.
        let mut json = json;
        json["active"] = "ollama".into();
        json["model"] = "llama3.2".into();
        std::fs::write(path(&dir), json.to_string()).unwrap();
        let gw = Gateway::load(&dir).unwrap();
        let mine = gw.find("ollama").unwrap();
        assert_eq!(
            (mine.kind, mine.base_url.as_str()),
            (Kind::Openai, "http://localhost:11434/v1")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_model_that_is_gone_is_replaced_by_the_nearest() {
        let list: Vec<String> = [
            "gemini-flash-latest",
            "gemini-3.8-flash",
            "gemini-4-neon",
            "gemini-3.5-flash-lite",
            "gemini-3.8-flash-tts",
            "gemini-embedding-2",
            "grok-4.7",
            "grok-4.20",
            "claude-opus-4-8",
            "claude-opus-5-5",
            "claude-haiku-5-5",
            "mistral-large-2512",
            "gpt-6-luna",
            "gpt-5.4-mini",
            "gpt-5.4-mini-transcribe",
            "openai/gpt-oss-120b",
        ]
        .map(str::to_owned)
        .to_vec();
        let near = |gone: &str, usual: Option<&str>| nearest_model(gone, &list, usual);
        assert_eq!(
            near("gemini-2.0-flash", None).as_deref(),
            Some("gemini-flash-latest")
        );
        assert_eq!(
            near("gemini-2.0-flash-lite", None).as_deref(),
            Some("gemini-3.5-flash-lite")
        );
        assert_eq!(
            near("claude-opus-4-1-20250805", None).as_deref(),
            Some("claude-opus-5-5")
        );
        assert_eq!(near("grok-3", None).as_deref(), Some("grok-4.7"));
        assert_eq!(
            near("gpt-4o-mini", Some("gpt-6-luna")).as_deref(),
            Some("gpt-5.4-mini")
        );
        // Nothing of its kind: the provider's usual model, if it is there.
        assert_eq!(
            near("llama-3.3-70b-versatile", Some("openai/gpt-oss-120b")).as_deref(),
            Some("openai/gpt-oss-120b")
        );
        assert_eq!(near("llama-3.3-70b-versatile", Some("not-there")), None);
        assert_eq!(
            near("gemini-4-neon", Some("gemini-flash-latest")),
            None,
            "it is still there: the fault is another one"
        );

        let now = |m: &str| current_model("https://gone.example/v1", m);
        assert_eq!(now("a"), "a");
        let seen = |from: &str, to: &str| {
            stand_ins()
                .lock()
                .unwrap()
                .insert(at_service("https://gone.example/v1/", from), to.into())
        };
        seen("a", "b");
        seen("b", "c");
        assert_eq!(
            (now("a").as_str(), now("b").as_str(), now("c").as_str()),
            ("c", "c", "c")
        );
        assert_eq!(
            current_model("https://other.example/v1", "a"),
            "a",
            "another service may well have it"
        );
    }

    #[test]
    fn brain_and_routes_validate_and_persist() {
        let dir = std::env::temp_dir().join(format!("ghost-gw-brain-{}", uuid::Uuid::new_v4()));
        let mut gw = Gateway::load(&dir).unwrap();
        let usual = presets()
            .into_iter()
            .find(|p| p.id == "gemini")
            .unwrap()
            .model;
        // Default brain is Gemini, even in a fresh gateway.
        assert_eq!(gw.brain_provider().unwrap().id, "gemini");
        assert_eq!(gw.brain_model(), usual);
        assert!(gw.set_brain("nope", None).is_err());
        gw.set_brain("deepseek", Some("deepseek-v4-pro")).unwrap();
        assert_eq!(gw.brain_model(), "deepseek-v4-pro");
        assert!(gw.set_route("software", "not-a-provider", None).is_err());
        assert!(gw.set_route("painting", "deepseek", None).is_err());
        assert!(gw
            .set_route("software", "openai", Some("not-listed"))
            .is_err());
        gw.set_route("software", "deepseek", Some("deepseek-flash"))
            .unwrap();
        gw.set_route("research", "gemini", None).unwrap();
        assert_eq!(gw.route_for("software").unwrap().provider, "deepseek");
        assert_eq!(gw.route_for("research").unwrap().model, usual);
        gw.save(&dir).unwrap();
        let back = Gateway::load(&dir).unwrap();
        assert_eq!(back.brain.provider, "deepseek");
        assert_eq!(back.brain.model, "deepseek-v4-pro");
        assert_eq!(back.routes.len(), 2);
        // Clearing a route is explicit, not an error.
        let mut gw = back;
        gw.set_route("software", "", None).unwrap();
        assert!(gw.route_for("software").is_none());
        // A deleted brain provider falls back to Gemini instead of breaking voice.
        gw.remove_provider("deepseek").unwrap();
        assert_eq!(gw.brain_provider().unwrap().id, "gemini");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_hides_keys_and_exposes_brain() {
        let dir = std::env::temp_dir().join(format!("ghost-gw-status-{}", uuid::Uuid::new_v4()));
        let mut gw = Gateway::load(&dir).unwrap();
        gw.set_route("team", "nvidia", None).unwrap();
        let s = status_json(&gw, &dir);
        assert_eq!(s["brain"]["provider"], "gemini");
        assert_eq!(s["routes"][0]["kind"], "team");
        assert_eq!(s["kinds"][0], "quick");
        let text = s.to_string();
        assert!(!text.contains("nvapi-"), "no key value in status");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A gateway with one server of the user's own and nothing else.
    fn own_server(dir: &Path, models: &[&str]) -> Gateway {
        std::fs::create_dir_all(dir).unwrap();
        let json = serde_json::json!({
            "active": "mine", "model": models[0],
            "removed": presets().iter().map(|p| p.id.clone()).collect::<Vec<_>>(),
            "providers": [{ "id": "mine", "label": "Mine", "kind": "openai", "base_url": "http://127.0.0.1:9/v1",
                "needs_key": false, "model": models[0], "models": models }],
            "routes": [{ "kind": "quick", "provider": "mine", "model": models[0] }]
        });
        std::fs::write(path(dir), json.to_string()).unwrap();
        Gateway::load(dir).unwrap()
    }

    #[test]
    fn a_chosen_model_that_cannot_do_the_job_is_passed_over() {
        let dir = std::env::temp_dir().join(format!("ghost-gw-fit-{}", uuid::Uuid::new_v4()));
        let gw = own_server(&dir, &["qwen3-0.6b", "qwen2.5:14b", "qwen2.5-vl:7b"]);
        let pick = |cap: &str, tools: bool| {
            gw.route_best_model_with_context(
                &dir,
                cap,
                true,
                tools,
                0,
                false,
                &[],
                &Default::default(),
            )
            .unwrap()
            .1
        };
        assert_eq!(
            pick("general", false),
            "qwen3-0.6b",
            "the user's choice, for work it can do"
        );
        assert_ne!(
            pick("general", true),
            "qwen3-0.6b",
            "not for work that needs tools"
        );
        assert_eq!(pick("vision", true), "qwen2.5-vl:7b");
        assert_eq!(
            (
                Gateway::billions("qwen3-0.6b"),
                Gateway::billions("llama-405b-instruct"),
                Gateway::billions("gpt-4o")
            ),
            (Some(0.6), Some(405.0), None)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_names_are_read_word_by_word() {
        assert!(
            Gateway::named("openai/gpt-5.4-mini", &["mini"])
                && Gateway::named("gemini-3.5-flash-lite", &["lite"])
        );
        for big in [
            "gemini-4-neon",
            "minimaxai/minimax-m4",
            "nvidia/nemotron-3.5-lightning-30b-a3b",
        ] {
            assert!(!Gateway::named(big, &["mini", "nano", "3b"]), "{big}");
        }
    }

    #[test]
    fn only_a_server_of_the_users_own_counts_as_local() {
        let at =
            |base: &str| Gateway::is_local_provider(&p("x", "x", Kind::Openai, base, "", "m", &[]));
        for local in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:1234/v1",
            "http://[::1]:8000/v1",
            "http://192.168.1.5:8000/v1",
            "http://nas.local/v1",
        ] {
            assert!(at(local), "{local}");
        }
        for out in [
            "https://api.example.com/v1",
            "https://localhost.example.com/v1",
            "http://8.8.8.8/v1",
            "not a url",
        ] {
            assert!(
                !at(out),
                "{out} needs no key, but it is not on this computer"
            );
        }
    }

    #[test]
    fn research_goes_to_gemini_and_offline_work_nowhere_but_home() {
        let dir = std::env::temp_dir().join(format!("ghost-gw-route-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut gw = Gateway::load(&dir).unwrap();
        // Make gemini and nvidia appear configured in the gateway for this routing check.
        for p in &mut gw.providers {
            if matches!(p.id.as_str(), "gemini" | "nvidia") {
                p.needs_key = false;
            }
        }
        let priors = std::collections::HashMap::new();
        let (p_res, m_res, _) = gw
            .route_best_model(&dir, "research", false, &priors)
            .unwrap();
        assert_eq!(
            p_res.id, "gemini",
            "research should route to Gemini model (got {}: {})",
            p_res.id, m_res
        );

        assert!(
            gw.route_best_model(&dir, "security_local", true, &priors)
                .is_none(),
            "no local server, so no model at all"
        );
        gw.upsert_openai("home", "Home", "http://127.0.0.1:9/v1", "some-model", "");
        let (p_off, ..) = gw
            .route_best_model(&dir, "security_local", true, &priors)
            .unwrap();
        assert_eq!(p_off.id, "home");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cut_off_nvidia_key_does_not_hide_a_good_one() {
        let good = || Some("nvapi-AbCdEf0123456789xyz".to_owned());
        let cut = || Some("nvapi-abcd".to_owned());
        assert_eq!(better_key("nvidia", cut(), good()), good());
        assert_eq!(better_key("nvidia", good(), cut()), good());
        assert_eq!(
            better_key("nvidia", cut(), None),
            cut(),
            "kept, so that the message can say what is wrong with it"
        );
        assert_eq!(
            better_key("openai", Some("a".into()), Some("b".into())),
            Some("a".into()),
            "the environment comes first"
        );
        assert_eq!(better_key("openai", None, None), None);
    }
    #[test]
    fn live_api_five_slots_cyclic_rotation_and_masking() {
        let dir = std::env::temp_dir().join(format!("ghost-gw-live5-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(live_slot_vault_name(0), "gemini");
        assert_eq!(live_slot_vault_name(1), "gemini_2");
        assert_eq!(live_slot_vault_name(4), "gemini_5");
        assert_eq!(mask_api_key("AIzaSyDummySecret7890"), "AIza••••7890");

        // Save slots 1, 3, and 5 cleanly into isolated temp vault (optional slots 2 & 4 left empty)
        super::super::vault::set(&dir, "gemini", "AIzaKeySlot1-AAAA").unwrap();
        super::super::vault::set(&dir, "gemini_3", "AIzaKeySlot3-CCCC").unwrap();
        super::super::vault::set(&dir, "gemini_5", "AIzaKeySlot5-EEEE").unwrap();

        let gw = Gateway::load(&dir).unwrap();
        let ordered: Vec<usize> = live_api_keys_ordered(&gw, &dir)
            .into_iter()
            .map(|(i, _)| i + 1)
            .collect();
        assert_eq!(ordered, vec![1, 3, 5]);

        // Rotate cyclically: 1 -> 3 -> 5 -> 1
        assert_eq!(rotate_live_api_slot(&dir, None).unwrap(), 2); // 0-based 2 = Slot 3
        assert_eq!(rotate_live_api_slot(&dir, None).unwrap(), 4); // 0-based 4 = Slot 5
        assert_eq!(rotate_live_api_slot(&dir, None).unwrap(), 0); // wraps back to Slot 1

        let status = live_api_status_json(&Gateway::load(&dir).unwrap(), &dir);
        assert_eq!(status["active_slot"], 1);
        assert_eq!(status["configured_count"], 3);
        assert_eq!(status["slots"].as_array().unwrap().len(), 5);
        assert_eq!(status["slots"][0]["required"], true);
        assert_eq!(status["slots"][1]["required"], false);
        assert!(
            !status.to_string().contains("AIzaKeySlot"),
            "raw keys must never appear in UI status"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
