//! Ghost's native ghost_claw layer: agent, channels, gateway and memory helpers.
//!
//! # What this brings
//! - `ModelCatalog`     — what well-known models can do and what they cost
//! - `ToolCallRepair`   — 5-step LLM JSON healing (fences, trailing commas, brackets, wrapping)
//! - `ParsedCommand`    — `/help`, `/status`, `/reset`, `/compact`, `!<bash>` parsing
//! - `DreamDiary`       — SQLite confidence-scored fact store (complementary to ghost_recall)
//! - `TranscriptStore`  — SQLite per-session turn transcript
//! - `CronScheduler`    — SQLite-backed job scheduler with run tracking
//! - `ChannelIdentity`  — multi-channel context (Discord/Slack/Telegram/WhatsApp/Webhook)
//! - `SystemPromptBuilder` — composable system prompt with tool list + workspace

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::db::Db;
use super::text::unix_ms;

// ── Model Catalog ─────────────────────────────────────────────────────────────

/// What a well-known model can do and what it costs.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelEntry {
    /// `maker/model`.
    pub id: &'static str,
    pub display_name: &'static str,
    pub context_window: usize,
    pub max_output_tokens: usize,
    /// USD per million tokens.
    pub input_per_m: f64,
    pub output_per_m: f64,
    /// Takes pictures.
    pub vision: bool,
    /// Thinks before it answers.
    pub reasoning: bool,
}

impl ModelEntry {
    pub fn provider(&self) -> &'static str {
        self.id.split('/').next().unwrap_or(self.id)
    }

    /// Estimate cost for `input_tokens` + `output_tokens`.
    pub fn estimate_usd(&self, input_tokens: usize, output_tokens: usize) -> f64 {
        (input_tokens as f64 / 1_000_000.0) * self.input_per_m
            + (output_tokens as f64 / 1_000_000.0) * self.output_per_m
    }
}

#[allow(clippy::too_many_arguments)]
const fn m(
    id: &'static str,
    display_name: &'static str,
    context_window: usize,
    max_output_tokens: usize,
    input_per_m: f64,
    output_per_m: f64,
    vision: bool,
    reasoning: bool,
) -> ModelEntry {
    ModelEntry {
        id,
        display_name,
        context_window,
        max_output_tokens,
        input_per_m,
        output_per_m,
        vision,
        reasoning,
    }
}

/// Limits and prices as OpenRouter's public list had them on 12 December 2026. Every one of
/// these calls tools. A model that is not here works just as well: nothing is assumed about it.
static MODELS: &[ModelEntry] = &[
    m(
        "anthropic/claude-fable-5-2",
        "Claude Fable 5.2",
        1_000_000,
        128_000,
        8.0,
        40.0,
        true,
        true,
    ),
    m(
        "anthropic/claude-haiku-5-5",
        "Claude Haiku 5.5",
        1_000_000,
        128_000,
        0.1,
        0.5,
        true,
        true,
    ),
    m(
        "anthropic/claude-opus-5-5",
        "Claude Opus 5.5",
        1_000_000,
        128_000,
        4.0,
        20.0,
        true,
        true,
    ),
    m(
        "anthropic/claude-sonnet-5-5",
        "Claude Sonnet 5.5",
        1_000_000,
        128_000,
        2.0,
        10.0,
        true,
        true,
    ),
    m(
        "deepseek/deepseek-v4-pro",
        "DeepSeek V4 Pro",
        1_048_576,
        393_216,
        0.39,
        1.56,
        false,
        true,
    ),
    m(
        "deepseek/deepseek-v4.1-flash",
        "DeepSeek V4.1 Flash",
        1_048_576,
        943_718,
        0.05,
        0.48,
        true,
        true,
    ),
    m(
        "google/gemini-3.5-flash-lite",
        "Gemini 3.5 Flash-Lite",
        1_048_576,
        65_536,
        0.3,
        2.5,
        true,
        true,
    ),
    m(
        "google/gemini-3.8-flash",
        "Gemini 3.8 Flash",
        1_048_576,
        65_536,
        0.825,
        4.125,
        true,
        true,
    ),
    m(
        "google/gemini-4-carbon",
        "Gemini 4 Carbon",
        1_048_576,
        943_718,
        4.0,
        20.0,
        true,
        true,
    ),
    m(
        "google/gemini-4-hydrogen",
        "Gemini 4 Hydrogen",
        1_048_576,
        943_718,
        1.5,
        7.5,
        true,
        true,
    ),
    m(
        "google/gemini-4-neon",
        "Gemini 4 Neon",
        1_048_576,
        943_718,
        3.0,
        15.0,
        true,
        true,
    ),
    m(
        "minimax/minimax-m3.1-flash",
        "MiniMax M3.1 Flash",
        1_048_576,
        524_288,
        0.15,
        0.6,
        true,
        true,
    ),
    m(
        "mistralai/mistral-large-4-0",
        "Mistral Large 4",
        1_048_576,
        262_144,
        0.7,
        2.1,
        true,
        true,
    ),
    m(
        "mistralai/mistral-small-2603",
        "Mistral Small (March 2026)",
        262_144,
        209_715,
        0.15,
        0.6,
        true,
        true,
    ),
    m(
        "moonshotai/kimi-k3.1-pro",
        "Kimi K3.1 Pro",
        1_048_576,
        693_000,
        0.253,
        8.1,
        true,
        true,
    ),
    m(
        "nvidia/nemotron-3.5-super-vl",
        "Nemotron 3.5 Super VL",
        1_048_576,
        943_718,
        0.15,
        0.47,
        true,
        true,
    ),
    m(
        "openai/gpt-6-luna",
        "GPT-6 Luna",
        1_050_000,
        128_000,
        0.1,
        0.5,
        true,
        true,
    ),
    m(
        "openai/gpt-6.1-terra",
        "GPT-6.1 Terra",
        1_050_000,
        128_000,
        1.0,
        5.0,
        true,
        true,
    ),
    m(
        "openai/gpt-6.2-sol",
        "GPT-6.2 Sol",
        1_050_000,
        128_000,
        2.0,
        10.0,
        true,
        true,
    ),
    m(
        "openai/gpt-6.3-astra",
        "GPT-6.3 Astra",
        1_050_000,
        128_000,
        8.0,
        40.0,
        true,
        true,
    ),
    m(
        "openai/gpt-oss-120b",
        "GPT-OSS 120B",
        131_072,
        117_964,
        0.09,
        0.36,
        false,
        true,
    ),
    m(
        "openai/gpt-oss-20b",
        "GPT-OSS 20B",
        131_072,
        117_964,
        0.03,
        0.13,
        false,
        true,
    ),
    m(
        "x-ai/grok-4.7",
        "Grok 4.7",
        500_000,
        450_000,
        2.0,
        6.0,
        true,
        true,
    ),
    m(
        "z-ai/glm-5.3-flash",
        "GLM 5.3 Flash",
        1_048_576,
        131_072,
        0.074,
        0.24,
        true,
        true,
    ),
];

/// A model's name without its maker and in one spelling: "Anthropic/Claude-Sonnet-5.5" and
/// "claude-sonnet-5-5" are the same model, whoever serves it.
fn bare_name(id: &str) -> String {
    let name = id.trim().rsplit('/').next().unwrap_or_default();
    name.split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .replace('.', "-")
}

/// The well-known models above. The models Ghost uses are the gateway's, not these.
#[derive(Clone, Copy)]
pub struct ModelCatalog;

impl ModelCatalog {
    pub fn find(self, id: &str) -> Option<&'static ModelEntry> {
        let want = bare_name(id);
        MODELS
            .iter()
            .find(|m| m.id == id.trim())
            .or_else(|| MODELS.iter().find(|m| bare_name(m.id) == want))
    }

    /// The models that can do what is asked, of one maker or family ("google", "gemini",
    /// "xAI") or of all.
    pub fn list(
        self,
        provider: Option<&str>,
        reasoning: bool,
        vision: bool,
    ) -> Vec<&'static ModelEntry> {
        let letters = |s: &str| {
            s.chars()
                .filter(char::is_ascii_alphanumeric)
                .collect::<String>()
                .to_ascii_lowercase()
        };
        let wanted = letters(provider.unwrap_or_default());
        MODELS
            .iter()
            .filter(|m| letters(m.id).contains(&wanted))
            .filter(|m| (!reasoning || m.reasoning) && (!vision || m.vision))
            .collect()
    }

    pub fn providers(self) -> Vec<&'static str> {
        let mut v: Vec<&str> = MODELS.iter().map(|m| m.provider()).collect();
        v.dedup();
        v
    }
}

// ── Tool Call Repair (LLM JSON healer) ───────────────────────────────────────

pub struct ToolCallRepair;

impl ToolCallRepair {
    /// Heal malformed LLM JSON output, one step at a time.
    pub fn repair_json(input: &str) -> Result<Value, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Ok(serde_json::json!({}));
        }

        // 1. Direct parse
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            return Ok(v);
        }

        // 2. Strip markdown code fences
        let stripped = Self::strip_code_fences(trimmed);
        if let Ok(v) = serde_json::from_str::<Value>(&stripped) {
            return Ok(v);
        }

        // 3. Remove trailing commas
        let no_trailing = Self::remove_trailing_commas(&stripped);
        if let Ok(v) = serde_json::from_str::<Value>(&no_trailing) {
            return Ok(v);
        }

        // 4. Balance unclosed brackets/braces
        let balanced = Self::balance_brackets(&no_trailing);
        if let Ok(v) = serde_json::from_str::<Value>(&balanced) {
            return Ok(v);
        }

        // 5. Windows paths with single backslashes, line breaks and quotes inside strings
        if let Ok(v) = super::workmethod::parse_json::<serde_json::Map<String, Value>>(trimmed) {
            return Ok(Value::Object(v));
        }

        // 6. Python's spelling, which some models use for arguments:
        //    {'path': 'C:/x', 'append': True} or {path: 'C:/x'}
        if let Some(py) = Self::from_python_literal(&stripped) {
            let py = Self::balance_brackets(&Self::remove_trailing_commas(&py));
            if let Ok(v) = serde_json::from_str::<Value>(&py) {
                return Ok(v);
            }
        }

        // 7. Wrap bare key:value pair in braces
        if balanced.contains(':') && !balanced.starts_with('{') {
            let wrapped = format!("{{{}}}", balanced);
            if let Ok(v) = serde_json::from_str::<Value>(&wrapped) {
                return Ok(v);
            }
        }

        Err(format!(
            "Unable to repair malformed JSON: {}",
            super::text::head(&input, 120)
        ))
    }

    fn strip_code_fences(input: &str) -> String {
        let mut s = input.trim();
        if s.starts_with("```") {
            if let Some(idx) = s.find('\n') {
                s = &s[idx + 1..];
            }
        }
        if s.ends_with("```") {
            s = &s[..s.len() - 3];
        }
        s.trim().to_string()
    }

    fn remove_trailing_commas(input: &str) -> String {
        let mut result = String::with_capacity(input.len());
        let chars: Vec<char> = input.chars().collect();
        let len = chars.len();
        let mut i = 0;
        let mut in_string = false;
        let mut escaped = false;

        while i < len {
            let c = chars[i];
            if c == '"' && !escaped {
                in_string = !in_string;
            }
            if c == '\\' && in_string {
                escaped = !escaped;
            } else {
                escaped = false;
            }

            if !in_string && c == ',' {
                let mut j = i + 1;
                while j < len && chars[j].is_whitespace() {
                    j += 1;
                }
                if j < len && (chars[j] == '}' || chars[j] == ']') {
                    i += 1;
                    continue;
                }
            }
            result.push(c);
            i += 1;
        }
        result
    }

    fn balance_brackets(input: &str) -> String {
        let mut result = input.to_string();
        // What is still open, so that it is closed in the right order.
        let mut open: Vec<char> = Vec::new();
        let mut in_string = false;
        let mut escaped = false;

        for c in input.chars() {
            if c == '"' && !escaped {
                in_string = !in_string;
            }
            if c == '\\' && in_string {
                escaped = !escaped;
            } else {
                escaped = false;
            }
            if !in_string {
                match c {
                    '{' => open.push('}'),
                    '[' => open.push(']'),
                    '}' | ']' => {
                        open.pop();
                    }
                    _ => {}
                }
            }
        }
        // Cut off in the middle of a text: what is missing is not known, so nothing is added.
        if !in_string {
            result.extend(open.iter().rev());
        }
        result
    }

    /// Python's spelling in JSON's: every string in double quotes, True/False/None as
    /// true/false/null, and a bare key quoted. None when a string never ends: a reply cut off
    /// in the middle of a text is not guessed at.
    fn from_python_literal(input: &str) -> Option<String> {
        let chars: Vec<char> = input.chars().collect();
        let mut out = String::with_capacity(input.len() + 8);
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '"' || c == '\'' {
                out.push('"');
                i += 1;
                loop {
                    let d = *chars.get(i)?;
                    if d == c {
                        break;
                    }
                    if d == '\\' {
                        let e = *chars.get(i + 1)?;
                        // `\'` needs no escape inside double quotes, and JSON has none.
                        if e != '\'' {
                            out.push('\\');
                        }
                        out.push(e);
                        i += 2;
                        continue;
                    }
                    if d == '"' {
                        out.push_str("\\\"");
                    } else {
                        out.push(d);
                    }
                    i += 1;
                }
                out.push('"');
                i += 1;
            } else if c.is_ascii_alphabetic() || c == '_' {
                let start = i;
                while chars
                    .get(i)
                    .is_some_and(|d| d.is_ascii_alphanumeric() || *d == '_')
                {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                let mut next = i;
                while chars.get(next).is_some_and(|d| d.is_whitespace()) {
                    next += 1;
                }
                match word.as_str() {
                    "True" | "true" => out.push_str("true"),
                    "False" | "false" => out.push_str("false"),
                    "None" | "null" => out.push_str("null"),
                    // A bare key, as in {path: 'C:/x'}.
                    _ if chars.get(next) == Some(&':') => {
                        out.push('"');
                        out.push_str(&word);
                        out.push('"');
                    }
                    _ => out.push_str(&word),
                }
            } else {
                out.push(c);
                i += 1;
            }
        }
        Some(out)
    }
}

// ── Command parser ────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandAction {
    Help,
    Status,
    Reset,
    Compact,
    QuickExec(String),
    Unknown(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedCommand {
    pub raw: String,
    pub name: String,
    pub args: Option<String>,
    pub action: CommandAction,
}

impl ParsedCommand {
    /// Returns `Some` when the input starts with `/` or `!`.
    pub fn parse(input: &str) -> Option<Self> {
        let t = input.trim();
        if t.starts_with('!') {
            let cmd = t.trim_start_matches('!').trim().to_string();
            return Some(Self {
                raw: t.to_string(),
                name: "quick_exec".into(),
                args: Some(cmd.clone()),
                action: CommandAction::QuickExec(cmd),
            });
        }
        if !t.starts_with('/') {
            return None;
        }
        let body = t.trim_start_matches('/');
        let mut parts = body.split_whitespace();
        let name = parts.next()?.to_lowercase();
        let rest = body[name.len()..].trim();
        let args = if rest.is_empty() {
            None
        } else {
            Some(rest.to_string())
        };
        let action = match name.as_str() {
            "help" => CommandAction::Help,
            "status" => CommandAction::Status,
            "reset" | "new" => CommandAction::Reset,
            "compact" => CommandAction::Compact,
            other => CommandAction::Unknown(other.to_string()),
        };
        Some(Self {
            raw: t.to_string(),
            name,
            args,
            action,
        })
    }

    pub fn help_text() -> &'static str {
        "Available commands:\n  /help - Display help\n  /status - Show agent status\n  /reset (or /new) - Reset conversation\n  /compact - Compact history\n  !<cmd> - Quick bash execute"
    }
}

// ── Channel identity ──────────────────────────────────────────────────────────

// ── System prompt builder ─────────────────────────────────────────────────────

// ── SQLite schema ─────────────────────────────────────────────────────────────

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(r#"
            CREATE TABLE IF NOT EXISTS ghost_claw_dream_diary (
                id         TEXT PRIMARY KEY,
                topic      TEXT NOT NULL,
                fact       TEXT NOT NULL,
                confidence REAL NOT NULL DEFAULT 0.8,
                agent_id   TEXT,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS ghost_claw_dream_topic ON ghost_claw_dream_diary(topic);
            CREATE INDEX IF NOT EXISTS ghost_claw_dream_agent ON ghost_claw_dream_diary(agent_id);

            CREATE TABLE IF NOT EXISTS ghost_claw_transcripts (
                id         TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                role       TEXT NOT NULL,
                content    TEXT NOT NULL,
                tool_calls TEXT,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS ghost_claw_transcript_sess ON ghost_claw_transcripts(session_id, created_at);

            CREATE TABLE IF NOT EXISTS ghost_claw_cron_jobs (
                id         TEXT PRIMARY KEY,
                name       TEXT NOT NULL,
                schedule   TEXT NOT NULL,
                payload    TEXT NOT NULL DEFAULT '{}',
                enabled    INTEGER NOT NULL DEFAULT 1,
                last_run   INTEGER,
                run_count  INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );
        "#)?;
        Ok(())
    })
}

// ── Dream diary ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DreamFact {
    pub id: String,
    pub topic: String,
    pub fact: String,
    pub confidence: f64,
    pub agent_id: Option<String>,
    pub created_at: i64,
}

pub fn dream_record(
    db: &Db,
    topic: &str,
    fact: &str,
    confidence: f64,
    agent_id: Option<&str>,
) -> Result<DreamFact> {
    let now = unix_ms();
    let entry = DreamFact {
        id: format!("drm-{:x}", now),
        topic: super::shield::redact(topic),
        fact: super::shield::redact(fact),
        confidence: confidence.clamp(0.0, 1.0),
        agent_id: agent_id.map(str::to_string),
        created_at: now,
    };
    let e = entry.clone();
    db.with(|c| {
        c.execute(
            "INSERT OR REPLACE INTO ghost_claw_dream_diary (id,topic,fact,confidence,agent_id,created_at) VALUES (?1,?2,?3,?4,?5,?6)",
            rusqlite::params![e.id, e.topic, e.fact, e.confidence, e.agent_id, e.created_at],
        )?;
        Ok(())
    })?;
    Ok(entry)
}

pub fn dream_recall(
    db: &Db,
    query: &str,
    agent_id: Option<&str>,
    limit: usize,
) -> Result<Vec<DreamFact>> {
    let ql = query.to_lowercase();
    let tokens: Vec<&str> = ql.split_whitespace().collect();
    let af = agent_id.map(str::to_string);
    let lim = limit.max(1) as i64;

    db.with(|c| {
        let mut stmt = if af.is_some() {
            c.prepare("SELECT id,topic,fact,confidence,agent_id,created_at FROM ghost_claw_dream_diary WHERE agent_id=?1 ORDER BY confidence DESC, created_at DESC LIMIT ?2")?
        } else {
            c.prepare("SELECT id,topic,fact,confidence,agent_id,created_at FROM ghost_claw_dream_diary ORDER BY confidence DESC, created_at DESC LIMIT ?1")?
        };

        let all: Vec<DreamFact> = if let Some(ref a) = af {
            stmt.query_map(rusqlite::params![a, lim], row_to_dream)?.filter_map(|r| r.ok()).collect()
        } else {
            stmt.query_map(rusqlite::params![lim * 10], row_to_dream)?.filter_map(|r| r.ok()).collect()
        };

        // BM25-style keyword filter
        let mut scored: Vec<(f64, DreamFact)> = all.into_iter().filter_map(|d| {
            let tl = d.topic.to_lowercase();
            let fl = d.fact.to_lowercase();
            let mut score = 0.0f64;
            for t in &tokens {
                if tl.contains(t) { score += 3.0; }
                if fl.contains(t) { score += 1.0; }
            }
            if tokens.is_empty() || score > 0.0 { Some((score + d.confidence, d)) } else { None }
        }).collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        Ok(scored.into_iter().take(limit.max(1)).map(|(_, d)| d).collect())
    })
}

fn row_to_dream(row: &rusqlite::Row) -> rusqlite::Result<DreamFact> {
    Ok(DreamFact {
        id: row.get(0)?,
        topic: row.get(1)?,
        fact: row.get(2)?,
        confidence: row.get(3)?,
        agent_id: row.get(4)?,
        created_at: row.get(5)?,
    })
}

// ── Transcript ────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TranscriptEntry {
    pub id: String,
    pub session_id: String,
    pub role: String,
    pub content: String,
    pub tool_calls: Option<String>,
    pub created_at: i64,
}

pub fn transcript_append(
    db: &Db,
    session_id: &str,
    role: &str,
    content: &str,
    tool_calls: Option<&str>,
) -> Result<TranscriptEntry> {
    let now = unix_ms();
    let entry = TranscriptEntry {
        id: format!("trx-{:x}", now),
        session_id: session_id.to_string(),
        role: role.to_string(),
        content: content.to_string(),
        tool_calls: tool_calls.map(str::to_string),
        created_at: now,
    };
    let e = entry.clone();
    db.with(|c| {
        c.execute(
            "INSERT INTO ghost_claw_transcripts (id,session_id,role,content,tool_calls,created_at) VALUES (?1,?2,?3,?4,?5,?6)",
            rusqlite::params![e.id, e.session_id, e.role, e.content, e.tool_calls, e.created_at],
        )?;
        Ok(())
    })?;
    Ok(entry)
}

pub fn transcript_get(db: &Db, session_id: &str, limit: usize) -> Result<Vec<TranscriptEntry>> {
    let sid = session_id.to_string();
    let lim = limit.max(1) as i64;
    db.with(|c| {
        let mut stmt = c.prepare(
            "SELECT id,session_id,role,content,tool_calls,created_at FROM ghost_claw_transcripts WHERE session_id=?1 ORDER BY created_at ASC LIMIT ?2"
        )?;
        let rows = stmt.query_map(rusqlite::params![sid, lim], |row| {
            Ok(TranscriptEntry { id: row.get(0)?, session_id: row.get(1)?, role: row.get(2)?,
                content: row.get(3)?, tool_calls: row.get(4)?, created_at: row.get(5)? })
        })?.filter_map(|r| r.ok()).collect();
        Ok(rows)
    })
}

// ── Cron scheduler ────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CronJob {
    pub id: String,
    pub name: String,
    pub schedule: String,
    pub payload: String,
    pub enabled: bool,
    pub last_run: Option<i64>,
    pub run_count: i64,
    pub created_at: i64,
}

pub fn cron_add(db: &Db, name: &str, schedule: &str, payload: &str) -> Result<CronJob> {
    CronSpec::parse(schedule).map_err(|e| anyhow::anyhow!(e))?;
    let schedule = schedule.split_whitespace().collect::<Vec<_>>().join(" ");
    let schedule = schedule.as_str();
    let now = unix_ms();
    let job = CronJob {
        id: format!("crn-{:x}", now),
        name: name.to_string(),
        schedule: schedule.to_string(),
        payload: payload.to_string(),
        enabled: true,
        last_run: None,
        run_count: 0,
        created_at: now,
    };
    let j = job.clone();
    db.with(|c| {
        c.execute(
            "INSERT INTO ghost_claw_cron_jobs (id,name,schedule,payload,enabled,last_run,run_count,created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            rusqlite::params![j.id, j.name, j.schedule, j.payload, 1i64, Option::<i64>::None, 0i64, j.created_at],
        )?;
        Ok(())
    })?;
    Ok(job)
}

pub fn cron_list(db: &Db) -> Result<Vec<CronJob>> {
    db.with(|c| {
        let mut stmt = c.prepare(
            "SELECT id,name,schedule,payload,enabled,last_run,run_count,created_at FROM ghost_claw_cron_jobs ORDER BY created_at ASC"
        )?;
        let rows = stmt.query_map([], row_to_cron)?.filter_map(|r| r.ok()).collect();
        Ok(rows)
    })
}

pub fn cron_set_enabled(db: &Db, id: &str, enabled: bool) -> Result<bool> {
    let v: i64 = if enabled { 1 } else { 0 };
    let id = id.to_string();
    let n = db.with(|c| {
        Ok(c.execute(
            // What was due while it was switched off is not made up for.
            "UPDATE ghost_claw_cron_jobs SET last_run=CASE WHEN ?1=1 AND enabled=0 THEN CAST(strftime('%s','now') AS INTEGER)*1000 ELSE last_run END, enabled=?1 WHERE id=?2",
            rusqlite::params![v, id],
        )?)
    })?;
    Ok(n > 0)
}

fn row_to_cron(row: &rusqlite::Row) -> rusqlite::Result<CronJob> {
    let enabled: i64 = row.get(4)?;
    Ok(CronJob {
        id: row.get(0)?,
        name: row.get(1)?,
        schedule: row.get(2)?,
        payload: row.get(3)?,
        enabled: enabled != 0,
        last_run: row.get(5)?,
        run_count: row.get(6)?,
        created_at: row.get(7)?,
    })
}

/// Standard 5-field cron (minute hour day-of-month month day-of-week) with
/// `*`, `a-b`, `a,b`, `*/n` and `a-b/n`; day-of-week 0 or 7 is Sunday.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronSpec {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    any_day: bool,
    any_weekday: bool,
}

impl CronSpec {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let f: Vec<&str> = expr.split_whitespace().collect();
        if f.len() != 5 {
            return Err(format!(
                "cron needs 5 fields (minute hour day month weekday), got {}",
                f.len()
            ));
        }
        let mut weekdays = cron_field(f[4], 0, 7)?;
        if weekdays & (1 << 7) != 0 {
            weekdays |= 1;
        }
        Ok(Self {
            minutes: cron_field(f[0], 0, 59)?,
            hours: cron_field(f[1], 0, 23)?,
            days: cron_field(f[2], 1, 31)?,
            months: cron_field(f[3], 1, 12)?,
            weekdays,
            any_day: f[2] == "*",
            any_weekday: f[4] == "*",
        })
    }

    pub fn matches<T: chrono::Datelike + chrono::Timelike>(&self, t: &T) -> bool {
        let bit = |set: u64, v: u32| set & (1u64 << v) != 0;
        let day_ok = bit(self.days, t.day());
        let wd_ok = bit(self.weekdays, t.weekday().num_days_from_sunday());
        // Vixie cron: when both day fields are restricted, either may match.
        let date_ok = match (self.any_day, self.any_weekday) {
            (true, true) => true,
            (true, false) => wd_ok,
            (false, true) => day_ok,
            (false, false) => day_ok || wd_ok,
        };
        bit(self.minutes, t.minute())
            && bit(self.hours, t.hour())
            && bit(self.months, t.month())
            && date_ok
    }
}

fn cron_field(field: &str, lo: u32, hi: u32) -> Result<u64, String> {
    let mut set = 0u64;
    for part in field.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (
                r,
                s.parse::<u32>()
                    .map_err(|_| format!("bad cron step in {part:?}"))?,
            ),
            None => (part, 1),
        };
        if step == 0 {
            return Err(format!("cron step 0 in {part:?}"));
        }
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (
                a.parse()
                    .map_err(|_| format!("bad cron value in {part:?}"))?,
                b.parse()
                    .map_err(|_| format!("bad cron value in {part:?}"))?,
            )
        } else {
            let v: u32 = range
                .parse()
                .map_err(|_| format!("bad cron value in {part:?}"))?;
            (v, if part.contains('/') { hi } else { v })
        };
        if a < lo || b > hi || a > b {
            return Err(format!("cron value out of range {lo}-{hi} in {part:?}"));
        }
        let mut v = a;
        while v <= b {
            set |= 1u64 << v;
            v += step;
        }
    }
    Ok(set)
}

/// Longest gap that is made up for: what was due while the PC slept is done once, late.
const CATCH_UP_MINUTES: i64 = 12 * 60;

/// The last minute before `minute` in which the job was due and nobody was there to start it.
fn missed(spec: &CronSpec, since_ms: i64, minute: i64) -> Option<i64> {
    let from = (since_ms / 60_000 + 1).max(minute - CATCH_UP_MINUTES);
    (from..minute).rev().find(|m| {
        chrono::DateTime::from_timestamp_millis(m * 60_000)
            .is_some_and(|t| spec.matches(&t.with_timezone(&chrono::Local)))
    })
}

/// Enabled jobs whose schedule matches the current local minute and that have
/// not run in it yet. Queue insertion and schedule advancement are atomic.
pub fn cron_enqueue_due(db: &Db, now_ms: i64) -> Result<Vec<CronJob>> {
    use std::sync::atomic::{AtomicI64, Ordering};
    static LAST_LOOK: AtomicI64 = AtomicI64::new(0);
    let Some(now) = chrono::DateTime::from_timestamp_millis(now_ms) else {
        return Ok(vec![]);
    };
    let local = now.with_timezone(&chrono::Local);
    let minute = now_ms / 60_000;
    // Looked at every second; a gap means that Ghost was closed or the PC asleep.
    let gap = now_ms - LAST_LOOK.swap(now_ms, Ordering::SeqCst) > 120_000;
    db.with(|c| {
        let tx = c.transaction()?;
        let jobs = {
            let mut stmt = tx.prepare("SELECT id,name,schedule,payload,enabled,last_run,run_count,created_at FROM ghost_claw_cron_jobs WHERE enabled = 1")?;
            let rows = stmt.query_map([], row_to_cron)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut due = Vec::new();
        for job in jobs {
            if job.last_run.is_some_and(|t| t / 60_000 >= minute) { continue; }
            let Ok(spec) = CronSpec::parse(&job.schedule) else { continue; };
            let due_at = if spec.matches(&local) {
                minute
            } else if let Some(m) = gap.then(|| missed(&spec, job.last_run.unwrap_or(job.created_at), minute)).flatten() {
                m
            } else {
                continue;
            };
            let id = format!("cron_{}_{}", job.id, due_at);
            let remind = serde_json::from_str::<Value>(job.payload.trim()).ok().and_then(|v| v["remind"].as_str().map(str::to_owned));
            let (kind, prompt) = match remind {
                Some(words) => ("reminder", words),
                None => ("agent", cron_prompt(&job)),
            };
            // `next_run_at` says when it was due, so that a late one can say so.
            tx.execute("INSERT OR IGNORE INTO tasks (id,kind,title,prompt,status,state,next_run_at,created_at,updated_at) VALUES (?1,?5,?2,?3,'queued','{}',?6,?4,?4)",
                rusqlite::params![id, job.name, prompt, now_ms, kind, due_at * 60_000])?;
            tx.execute("INSERT INTO task_events (task_id,ts,text) VALUES (?1,?2,'Queued by cron.')", rusqlite::params![id, now_ms])?;
            tx.execute("UPDATE ghost_claw_cron_jobs SET last_run=?1,run_count=run_count+1 WHERE id=?2", rusqlite::params![now_ms, job.id])?;
            due.push(job);
        }
        tx.commit()?;
        Ok(due)
    })
}

/// What a fired job asks the agent to do: the payload's `prompt` (or `task`),
/// a plain-text payload, or else the job name.
pub fn cron_prompt(job: &CronJob) -> String {
    let p = job.payload.trim();
    if let Ok(v) = serde_json::from_str::<Value>(p) {
        for key in ["prompt", "task", "message"] {
            if let Some(s) = v[key].as_str().filter(|s| !s.trim().is_empty()) {
                return s.to_string();
            }
        }
        return job.name.clone();
    }
    if p.is_empty() {
        job.name.clone()
    } else {
        p.to_string()
    }
}

// ── Tool-facing formatters ────────────────────────────────────────────────────

pub fn format_model_entry(m: &ModelEntry) -> String {
    let mut can = vec!["tools"];
    if m.vision {
        can.push("vision");
    }
    if m.reasoning {
        can.push("reasoning");
    }
    format!(
        "**{}** ({}) | context {} | ${} in / ${} out per 1M tokens | {}",
        m.id,
        m.display_name,
        m.context_window,
        m.input_per_m,
        m.output_per_m,
        can.join(", ")
    )
}

pub fn format_dream(d: &DreamFact) -> String {
    format!(
        "[{}] ({:.0}%) **{}**: {}",
        d.id,
        d.confidence * 100.0,
        d.topic,
        d.fact
    )
}

pub fn format_transcript(entries: &[TranscriptEntry]) -> String {
    if entries.is_empty() {
        return "Empty transcript.".to_string();
    }
    entries
        .iter()
        .map(|e| {
            let tc = e
                .tool_calls
                .as_deref()
                .map(|t| format!(" [tools: {}]", super::text::head(&t, 60)))
                .unwrap_or_default();
            format!(
                "[{}] {}{}: {}",
                e.role,
                e.id,
                tc,
                super::text::preview(&e.content, 120)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn format_cron_job(j: &CronJob) -> String {
    let enabled = if j.enabled { "✓" } else { "✗" };
    let last = j
        .last_run
        .map(|ms| format!("{ms}"))
        .unwrap_or_else(|| "never".to_string());
    format!(
        "[{}] {enabled} {} ({}) runs:{} last:{}",
        j.id, j.name, j.schedule, j.run_count, last
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};

    #[test]
    fn a_model_is_found_without_its_provider() {
        let id = |name: &str| ModelCatalog.find(name).map(|m| m.id);
        assert_eq!(id("gpt-6-luna"), Some("openai/gpt-6-luna"));
        assert_eq!(id(" GPT-6.2-Sol "), Some("openai/gpt-6.2-sol"));
        assert_eq!(
            id("anthropic/claude-opus-5-5"),
            Some("anthropic/claude-opus-5-5")
        );
        assert_eq!(
            id("anthropic/claude-opus-5.5"),
            Some("anthropic/claude-opus-5-5"),
            "OpenRouter's spelling"
        );
        assert_eq!(
            id("minimaxai/minimax-m3.1-flash"),
            Some("minimax/minimax-m3.1-flash"),
            "another server's name for the maker"
        );
        assert!(id("gpt-6").is_none() && id("").is_none());
        for (i, m) in MODELS.iter().enumerate() {
            assert!(
                MODELS[i + 1..]
                    .iter()
                    .all(|o| bare_name(o.id) != bare_name(m.id)),
                "{} is in the list twice",
                m.id
            );
        }
    }

    #[test]
    fn the_model_list_is_filtered_by_everything_asked() {
        let ids = |p: Option<&str>, r, v| {
            ModelCatalog
                .list(p, r, v)
                .iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(None, false, false).len(), MODELS.len());
        assert_eq!(
            ids(Some("DeepSeek"), false, true),
            ["deepseek/deepseek-v4.1-flash"]
        );
        assert_eq!(ids(Some("xAI"), true, false), ["x-ai/grok-4.7"]);
        assert!(ids(Some("gemini"), false, false).len() >= 4);
        assert!(ids(Some("nobody"), false, false).is_empty());
        let luna = ModelCatalog.find("gpt-6-luna").unwrap();
        assert!((luna.estimate_usd(1_000_000, 2_000_000) - 1.1).abs() < 1e-9);
    }

    #[test]
    fn cron_parse_and_match() {
        let t = Local.with_ymd_and_hms(2026, 11, 23, 9, 0, 0).unwrap(); // Monday
        assert!(CronSpec::parse("0 9 * * 1-5").unwrap().matches(&t));
        assert!(!CronSpec::parse("0 9 * * 0,6").unwrap().matches(&t));
        assert!(CronSpec::parse("*/15 * * * *").unwrap().matches(&t));
        assert!(!CronSpec::parse("5/15 * * * *").unwrap().matches(&t));
        assert!(CronSpec::parse("0 9 1 * 1").unwrap().matches(&t));
        assert!(CronSpec::parse("0 9 * * 7")
            .unwrap()
            .matches(&Local.with_ymd_and_hms(2026, 11, 22, 9, 0, 0).unwrap()));
        for bad in [
            "",
            "* * * *",
            "60 * * * *",
            "* * * * 8",
            "*/0 * * * *",
            "a * * * *",
            "5-1 * * * *",
        ] {
            assert!(CronSpec::parse(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn what_was_due_while_away_is_made_up_for_once() {
        use chrono::TimeZone;
        let spec = CronSpec::parse("0 9 * * *").unwrap();
        let at = |d: u32, h: u32, m: u32| {
            chrono::Local
                .with_ymd_and_hms(2026, 12, d, h, m, 0)
                .unwrap()
                .timestamp_millis()
        };
        let nine = at(1, 9, 0) / 60_000;
        assert_eq!(
            missed(&spec, at(1, 8, 0), at(1, 9, 40) / 60_000),
            Some(nine)
        );
        assert_eq!(
            missed(&spec, at(1, 9, 0), at(1, 9, 40) / 60_000),
            None,
            "it ran"
        );
        assert_eq!(
            missed(&spec, at(1, 9, 10), at(1, 9, 40) / 60_000),
            None,
            "made after it was due"
        );
        assert_eq!(
            missed(&spec, at(1, 8, 0), at(1, 22, 0) / 60_000),
            None,
            "too long ago"
        );
    }

    #[test]
    fn cron_fires_once_per_minute() {
        let db = Db::in_memory().unwrap();
        assert!(cron_add(&db, "bad", "every day", "{}").is_err());
        let job = cron_add(
            &db,
            "Standup",
            "* * * * *",
            r#"{"prompt":"Summarize my day"}"#,
        )
        .unwrap();
        assert_eq!(cron_prompt(&job), "Summarize my day");
        let now = unix_ms();
        assert_eq!(cron_enqueue_due(&db, now).unwrap().len(), 1);
        assert!(cron_enqueue_due(&db, now).unwrap().is_empty());
        assert_eq!(cron_enqueue_due(&db, now + 60_000).unwrap().len(), 1);
        cron_set_enabled(&db, &job.id, false).unwrap();
        assert!(cron_enqueue_due(&db, now + 120_000).unwrap().is_empty());
        let count: i64 = db
            .with(|c| Ok(c.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(count, 2, "one durable task per cron occurrence");
        cron_set_enabled(&db, &job.id, true).unwrap();
        db.with(|c| { c.execute_batch("CREATE TRIGGER reject_task BEFORE INSERT ON tasks BEGIN SELECT RAISE(ABORT, 'disk simulation'); END;")?; Ok(()) }).unwrap();
        assert!(cron_enqueue_due(&db, now + 180_000).is_err());
        db.with(|c| {
            c.execute_batch("DROP TRIGGER reject_task;")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            cron_enqueue_due(&db, now + 180_000).unwrap().len(),
            1,
            "failed enqueue must not consume the schedule"
        );
    }
}
