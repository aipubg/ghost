//! Every service that speaks OpenAI's format: NVIDIA, Gemini, DeepSeek, OpenRouter, Groq, a
//! server of the user's own, and OpenAI itself.
//!
//! They agree on the broad lines only. One calls the length limit something else, the next
//! takes no pictures, a third wants its own notes back with every tool call. Little of that is
//! written down here per service: what a server refuses, it says, and the request is written
//! again its way (`Quirks`). That is remembered for as long as Ghost runs.
//!
//! OpenAI's own models call tools through its newer Responses API only, so api.openai.com is
//! spoken to in that format; everybody else gets `/chat/completions`.

use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use super::gateway::{self, GatewayProvider, Kind};
use super::provider::{
    api_error, call_limit, error_text, http, model_is_gone, model_sees_images, read_json, recorded,
    room_for, send_with_retry, Block, Events, Image, Provider, Request, Response, Role, Stop,
    ToolSpec, Usage,
};

/// Google's own stand-in for a signature that was never given (the call came from another model).
const NO_SIGNATURE: &str = "skip_thought_signature_validator";

pub struct OpenAi {
    client: reqwest::Client,
    /// Provider id, as the gateway and the model pool know it.
    name: String,
    label: String,
    base: String,
    host: String,
    key: String,
    model: String,
    /// None: decided by the model's name.
    vision: Option<bool>,
    max_out: u32,
}

// ── What each server wants done differently ──────────────────────────────────

#[derive(Clone, Default, Debug, PartialEq)]
struct Quirks {
    /// Calls the length limit `max_completion_tokens`.
    completion_tokens: bool,
    /// The longest answer it allows.
    max_out: Option<u32>,
    no_stream_options: bool,
    /// Takes no pictures.
    blind: bool,
    no_effort: bool,
    /// Wants Google's signature on tool calls.
    signed: bool,
    /// Wants `reasoning_content` in each of its messages: 1 fills in what is missing, 2 turns
    /// thinking off.
    reasoning: u8,
    /// Takes nothing back but the standard fields.
    plain: bool,
    no_system: bool,
    /// Wants nine letters and digits as the id of a tool call.
    short_ids: bool,
    /// Wants a word of its own between a tool's result and the next thing the user says.
    reply_first: bool,
}

/// What holds for one request only.
#[derive(Default)]
struct Once {
    max_out: Option<u32>,
    no_pictures: bool,
}

fn known_quirks() -> &'static Mutex<HashMap<String, Quirks>> {
    static Q: OnceLock<Mutex<HashMap<String, Quirks>>> = OnceLock::new();
    Q.get_or_init(Default::default)
}

fn quirks_of(origin: &str) -> Quirks {
    known_quirks()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(origin)
        .cloned()
        .unwrap_or_default()
}

/// Where a reply came from: its notes are worth something only there.
fn origin(base: &str, model: &str) -> String {
    format!("{} {model}", base.trim_end_matches('/'))
}

/// Whether this model has turned a picture down since Ghost started.
pub fn refused_pictures(base: &str, model: &str) -> bool {
    quirks_of(&origin(base, model)).blind
}

/// The whole numbers in a text; "8,192" is one.
fn numbers(text: &str) -> Vec<u64> {
    let b: Vec<char> = text.chars().collect();
    let digit = |i: usize| b.get(i).is_some_and(char::is_ascii_digit);
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        if !digit(i) {
            i += 1;
            continue;
        }
        let mut n = String::new();
        loop {
            while digit(i) {
                n.push(b[i]);
                i += 1;
            }
            let thousands = b.get(i) == Some(&',')
                && n.len() <= 9
                && (1..=3).all(|k| digit(i + k))
                && !digit(i + 4);
            if !thousands {
                break;
            }
            i += 1;
        }
        out.extend(n.parse::<u64>());
    }
    out
}

/// How long an answer may be after a refusal that says so, and whether that is so for this
/// request only: what is left beside the question, or the largest length that is named.
fn allowed_length(said: &str, asked: u32) -> Option<(u32, bool)> {
    let asked = u64::from(asked);
    let nums = numbers(said);
    let after = |words: &[&str]| {
        words
            .iter()
            .find_map(|w| said.split(w).nth(1))
            .and_then(|rest| numbers(rest).first().copied())
    };
    let before = |words: &[&str]| {
        words
            .iter()
            .find_map(|w| said.find(w))
            .and_then(|at| numbers(&said[..at]).last().copied())
    };
    let context = after(&[
        "context length is",
        "context length of",
        "context window of",
        "context window is",
        "must be <=",
    ]);
    // "requested 16100 tokens (100 in the messages, 16000 in the completion)"
    let question = nums
        .iter()
        .find(|n| **n > asked && nums.contains(&(**n - asked)))
        .map(|total| total - asked)
        .or_else(|| {
            before(&[
                " input tokens",
                " `inputs` tokens",
                " in the messages",
                " of text input",
                " prompt tokens",
            ])
        });
    if let (Some(context), Some(question)) = (context, question) {
        let left = context.checked_sub(question + 32)?;
        return (256..asked).contains(&left).then_some((left as u32, true));
    }
    let named = nums
        .iter()
        .copied()
        .filter(|n| (256..asked).contains(n))
        .max();
    let length = match named {
        Some(n) => n - u64::from(said.contains("exclusive")),
        None if asked > 1024 => asked / 2,
        None => return None,
    };
    Some((length as u32, said.contains("afford")))
}

impl Quirks {
    /// Learns from a refusal how to write the request instead. False when it says nothing
    /// that could be done differently.
    fn learn(&mut self, refusal: &str, sent: &Value, once: &mut Once) -> bool {
        let said = refusal.to_ascii_lowercase();
        let says = |parts: &[&str]| parts.iter().any(|p| said.contains(p));
        let first = |flag: &mut bool| !std::mem::replace(flag, true);

        if says(&["thought_signature", "thought signature"]) {
            return first(&mut self.signed);
        }
        if says(&["reasoning_content"]) && says(&["must be passed", "missing", "required"]) {
            self.reasoning += 1;
            return self.reasoning <= 2;
        }
        if says(&["stream_options", "include_usage"]) {
            return first(&mut self.no_stream_options);
        }
        if says(&["reasoning_effort", "reasoning effort", "reasoning.effort"]) {
            return first(&mut self.no_effort);
        }
        if says(&["tool call id", "tool_call_id"]) && says(&["length of 9"]) {
            return first(&mut self.short_ids);
        }
        if says(&["'user' after role 'tool'", "\"user\" after role \"tool\""]) {
            return first(&mut self.reply_first);
        }
        if says(&[
            "system role",
            "role 'system'",
            "role \"system\"",
            "system message",
            "system instruction",
            "developer instruction",
        ]) && says(&[
            "not support",
            "unsupported",
            "not allowed",
            "not enabled",
            "invalid",
        ]) {
            return first(&mut self.no_system);
        }
        if says(&["max_completion_tokens"])
            && sent.get("max_tokens").is_some()
            && says(&["unsupported", "not supported", "instead"])
        {
            return first(&mut self.completion_tokens);
        }
        let asked = ["max_tokens", "max_completion_tokens", "max_output_tokens"]
            .iter()
            .find_map(|k| sent[*k].as_u64());
        if says(&[
            "max_tokens",
            "max_completion_tokens",
            "max_output_tokens",
            "maxoutputtokens",
            "max_new_tokens",
            "output tokens",
            "context length",
            "context window",
        ]) {
            let Some((length, now_only)) = allowed_length(&said, asked.unwrap_or(0) as u32) else {
                return false;
            };
            if now_only {
                once.max_out = Some(length);
            } else {
                self.max_out = Some(length);
            }
            return true;
        }
        if has_pictures(&sent["messages"]) || has_pictures(&sent["input"]) {
            // Something is wrong with this picture, or with how many there are.
            if says(&[
                "too large",
                "too big",
                "too many",
                "exceed",
                "process",
                "decode",
                "corrupt",
                "invalid image",
                "dimension",
            ]) && says(&[
                "image",
                "picture",
                "media",
                "payload",
                "request entity",
                "base64",
            ]) {
                return first(&mut once.no_pictures);
            }
            if says(&[
                "image",
                "vision",
                "multimodal",
                "multi-modal",
                "must be a string",
                "valid string",
                "expected a string",
                "expected string",
                "expected `text`",
                "content type",
            ]) {
                return first(&mut self.blind);
            }
        }
        if says(&[
            "reasoning",
            "extra_content",
            "extra inputs",
            "extra fields",
            "extra_forbidden",
            "additional propert",
            "unknown field",
            "unknown name",
            "unrecognized",
            "unexpected keyword",
            "not persisted",
        ]) {
            return first(&mut self.plain);
        }
        false
    }
}

fn has_pictures(body: &Value) -> bool {
    match body {
        Value::Array(a) => a.iter().any(has_pictures),
        Value::Object(o) => o.contains_key("image_url") || o.values().any(has_pictures),
        _ => false,
    }
}

/// Whether to say how hard to think. A server that does not know the word may refuse the
/// request or think it is a mistake, so only those known to take it are told.
fn takes_effort(host: &str, model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    host.ends_with("googleapis.com")
        || host == "openrouter.ai"
        || m.contains("gpt-oss")
        || m.contains("minimax-m3")
}

// ── Writing a request ────────────────────────────────────────────────────────

fn merge(into: &mut Value, extra: &Value) {
    if let (Some(into), Some(extra)) = (into.as_object_mut(), extra.as_object()) {
        into.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
}

fn data_url(i: &Image) -> String {
    format!("data:{};base64,{}", i.media_type, i.data_b64)
}

fn texts(blocks: &[Block]) -> String {
    let t: Vec<&str> = blocks
        .iter()
        .filter_map(|b| {
            if let Block::Text(t) = b {
                Some(t.as_str())
            } else {
                None
            }
        })
        .collect();
    t.join("\n")
}

/// A tool's output as it goes back to the model.
fn result_text(text: &str, is_error: bool) -> String {
    match (is_error, text.is_empty()) {
        (true, _) => format!("ERROR: {text}"),
        (false, true) => "(no output)".into(),
        (false, false) => text.to_owned(),
    }
}

/// How one request is written, for one server as it is known now.
struct Draft<'a> {
    req: &'a Request<'a>,
    model: &'a str,
    host: &'a str,
    /// Where the reply will come from; notes from anywhere else are left out.
    origin: String,
    quirks: &'a Quirks,
    room: u32,
    /// Why pictures are left out, when they are.
    no_pictures: Option<&'static str>,
    stream: bool,
}

impl Draft<'_> {
    fn id(&self, id: &str) -> String {
        if self.quirks.short_ids {
            super::text::sha256_hex(id.as_bytes())[..9].to_owned()
        } else {
            id.to_owned()
        }
    }

    /// The notes a message came with, if this very model wrote it.
    fn notes<'m>(&self, raw: &'m Option<Value>) -> Option<&'m Value> {
        raw.as_ref()
            .filter(|r| !self.quirks.plain && r["from"] == self.origin.as_str())
    }

    fn assistant(&self, blocks: &[Block], raw: &Option<Value>) -> Value {
        let notes = self.notes(raw);
        let mut calls: Vec<Value> = Vec::new();
        for b in blocks {
            let Block::ToolUse { id, name, input } = b else {
                continue;
            };
            let mut call = json!({
                "id": self.id(id), "type": "function",
                "function": { "name": name, "arguments": input.to_string() }
            });
            if let Some(n) = notes {
                merge(&mut call, &n["calls"][id.as_str()]);
            }
            calls.push(call);
        }
        // Google checks the first call of each message.
        if self.quirks.signed || self.host.ends_with("googleapis.com") {
            if let Some(call) = calls
                .first_mut()
                .filter(|c| c["extra_content"]["google"]["thought_signature"].is_null())
            {
                call["extra_content"] = json!({ "google": { "thought_signature": NO_SIGNATURE } });
            }
        }
        let mut msg = json!({ "role": "assistant", "content": texts(blocks) });
        if let Some(n) = notes {
            merge(&mut msg, &n["message"]);
        }
        if self.quirks.reasoning > 0 && msg["reasoning_content"].is_null() {
            msg["reasoning_content"] = json!("(not recorded)");
        }
        if !calls.is_empty() {
            msg["tool_calls"] = json!(calls);
        }
        msg
    }

    fn chat_messages(&self) -> Vec<Value> {
        let mut out = Vec::new();
        let mut system = Some(self.req.system).filter(|s| !s.trim().is_empty());
        if !self.quirks.no_system {
            if let Some(s) = system.take() {
                out.push(json!({ "role": "system", "content": s }));
            }
        }
        for m in self.req.messages {
            if m.role == Role::Assistant {
                out.push(self.assistant(&m.blocks, &m.raw));
                continue;
            }
            let (mut parts, mut shown) = (Vec::new(), Vec::new());
            if let Some(s) = system.take() {
                parts.push(json!({ "type": "text", "text": s }));
            }
            for b in &m.blocks {
                match b {
                    Block::Text(t) => parts.push(json!({ "type": "text", "text": t })),
                    Block::Image(i) => parts
                        .push(json!({ "type": "image_url", "image_url": { "url": data_url(i) } })),
                    Block::ToolResult {
                        id,
                        text,
                        image,
                        is_error,
                    } => {
                        out.push(json!({ "role": "tool", "tool_call_id": self.id(id), "content": result_text(text, *is_error) }));
                        // The result itself takes only text, so its picture follows it.
                        if let Some(i) = image {
                            shown.push(json!({ "type": "text", "text": "The picture from the tool result above:" }));
                            shown.push(
                                json!({ "type": "image_url", "image_url": { "url": data_url(i) } }),
                            );
                        }
                    }
                    Block::ToolUse { .. } => {}
                }
            }
            parts.append(&mut shown);
            if parts.is_empty() {
                continue;
            }
            if self.quirks.reply_first && out.last().is_some_and(|m| m["role"] == "tool") {
                out.push(json!({ "role": "assistant", "content": "I have the result." }));
            }
            match self.no_pictures {
                None if has_pictures(&json!(parts)) => {
                    out.push(json!({ "role": "user", "content": parts }))
                }
                // Plain text is what every server takes.
                _ => {
                    let mut lines: Vec<&str> =
                        parts.iter().filter_map(|p| p["text"].as_str()).collect();
                    if has_pictures(&json!(parts)) {
                        lines.extend(self.no_pictures);
                    }
                    out.push(json!({ "role": "user", "content": lines.join("\n") }));
                }
            }
        }
        out
    }

    fn chat(&self) -> Value {
        let q = self.quirks;
        let mut body = json!({ "model": self.model, "messages": self.chat_messages() });
        body[if q.completion_tokens {
            "max_completion_tokens"
        } else {
            "max_tokens"
        }] = json!(self.room);
        if !self.req.tools.is_empty() {
            let function = |t: &ToolSpec| json!({ "name": t.name, "description": t.description, "parameters": super::catalog::schema_for_model(&t.input_schema) });
            body["tools"] = self
                .req
                .tools
                .iter()
                .map(|t| json!({ "type": "function", "function": function(t) }))
                .collect();
        }
        if !q.no_effort && takes_effort(self.host, self.model) {
            body["reasoning_effort"] = json!(self.req.effort.as_str());
        }
        if q.reasoning > 1 {
            body["thinking"] = json!({ "type": "disabled" });
        }
        if self.stream {
            body["stream"] = json!(true);
            // Without this most servers send no token counts when streaming.
            if !q.no_stream_options {
                body["stream_options"] = json!({ "include_usage": true });
            }
        }
        body
    }

    /// The same request for OpenAI's Responses API, which keeps nothing: what it wrote
    /// before, its sealed reasoning included, goes back as it came.
    fn responses(&self) -> Value {
        let picture = |i: &Image| json!({ "type": "input_image", "image_url": data_url(i) });
        let left_out = || {
            self.no_pictures
                .map(|why| json!({ "type": "input_text", "text": why }))
        };
        let mut input: Vec<Value> = Vec::new();
        for m in self.req.messages {
            if m.role == Role::Assistant {
                if let Some(own) = self.notes(&m.raw).and_then(|n| n["output"].as_array()) {
                    input.extend(own.iter().cloned());
                    continue;
                }
                let text = texts(&m.blocks);
                if !text.trim().is_empty() {
                    input.push(json!({ "role": "assistant", "content": text }));
                }
                for b in &m.blocks {
                    if let Block::ToolUse {
                        id,
                        name,
                        input: args,
                    } = b
                    {
                        input.push(json!({ "type": "function_call", "call_id": id, "name": name, "arguments": args.to_string() }));
                    }
                }
                continue;
            }
            let mut parts = Vec::new();
            for b in &m.blocks {
                match b {
                    Block::Text(t) => parts.push(json!({ "type": "input_text", "text": t })),
                    Block::Image(i) => parts.push(left_out().unwrap_or_else(|| picture(i))),
                    Block::ToolResult {
                        id,
                        text,
                        image,
                        is_error,
                    } => {
                        let text = result_text(text, *is_error);
                        let output = match image {
                            Some(i) => {
                                json!([{ "type": "input_text", "text": text }, left_out().unwrap_or_else(|| picture(i))])
                            }
                            None => json!(text),
                        };
                        input.push(json!({ "type": "function_call_output", "call_id": id, "output": output }));
                    }
                    Block::ToolUse { .. } => {}
                }
            }
            if !parts.is_empty() {
                input.push(json!({ "role": "user", "content": parts }));
            }
        }
        let mut body = json!({
            "model": self.model, "instructions": self.req.system, "input": input,
            "max_output_tokens": self.room, "store": false, "stream": self.stream,
        });
        if !self.quirks.no_effort {
            body["reasoning"] = json!({ "effort": self.req.effort.as_str() });
        }
        if !self.req.tools.is_empty() {
            let tool = |t: &ToolSpec| {
                json!({ "type": "function", "name": t.name, "description": t.description, "strict": false,
                    "parameters": super::catalog::schema_for_model(&t.input_schema) })
            };
            body["tools"] = self.req.tools.iter().map(tool).collect();
        }
        body
    }
}

// ── Reading a reply ──────────────────────────────────────────────────────────

/// The arguments of a tool call as a server sent them. What cannot be read stays a string,
/// which the execution boundary refuses with a message the model can act on.
pub fn parse_tool_arguments(raw_args: &str) -> Value {
    let t = raw_args.trim();
    if matches!(t, "" | "\"\"") {
        return json!({});
    }
    match serde_json::from_str::<Value>(t) {
        // Encoded twice.
        Ok(Value::String(inner)) if inner.trim_start().starts_with('{') => {
            let v = parse_tool_arguments(&inner);
            if v.is_object() {
                return v;
            }
        }
        Ok(v) if !v.is_string() => return v,
        _ => {}
    }
    // Some servers send an empty object first and the real arguments after it.
    let real = t
        .strip_prefix("{}")
        .map(str::trim_start)
        .filter(|r| r.starts_with('{'))
        .unwrap_or(t);
    super::ghost_claw::ToolCallRepair::repair_json(real)
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::String(raw_args.to_owned()))
}

/// The part of a reply that is meant to be read, without the thinking that some servers leave
/// in front of it. Empty while that thinking is still going on.
fn visible(raw: &str) -> &str {
    let t = raw.trim_start();
    if !t.starts_with("<think") {
        return if "<think".starts_with(t) { "" } else { raw };
    }
    let end = t
        .find("</think")
        .and_then(|i| t[i..].find('>').map(|e| i + e + 1));
    end.map_or("", |e| t[e..].trim_start())
}

/// The text of a message: a string, or (Mistral) a list of pieces of which some are thinking.
fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) if s.trim_start().starts_with("<think") && !s.contains("</think") => {
            String::new()
        }
        Value::String(s) if s.contains("</think") => {
            super::workmethod::strip_thinking(s).trim_start().to_owned()
        }
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p["type"] == "text")
            .filter_map(|p| p["text"].as_str())
            .collect(),
        _ => String::new(),
    }
}

fn new_call_id(i: usize) -> String {
    format!("call_{i}_{}", super::text::unix_ms())
}

/// Tokens of a reply. A server that counts none gets an estimate, about four characters each,
/// so that usage still shows.
fn usage_of(u: &Value, sent: usize, said: &[Block]) -> Usage {
    let count = |keys: &[&str]| keys.iter().find_map(|k| u[*k].as_u64()).unwrap_or(0);
    let (input, output) = (
        count(&["prompt_tokens", "input_tokens"]),
        count(&["completion_tokens", "output_tokens"]),
    );
    let details = [&u["prompt_tokens_details"], &u["input_tokens_details"]];
    let cache_read = details
        .iter()
        .find_map(|d| d["cached_tokens"].as_u64())
        .unwrap_or(0);
    if input + output > 0 || sent == 0 {
        return Usage {
            input,
            output,
            cache_read,
        };
    }
    let chars: usize = said
        .iter()
        .map(|b| match b {
            Block::Text(t) => t.len(),
            Block::ToolUse { name, input, .. } => name.len() + input.to_string().len(),
            _ => 0,
        })
        .sum();
    Usage {
        input: sent as u64 / 4,
        output: (chars as u64 / 4).max(1),
        cache_read: 0,
    }
}

/// A chat-completions reply. Tolerates arguments sent as an object and missing call ids.
/// `from` is where it came from, `sent` how many characters asked for it (0: not known).
fn parse_chat(val: &Value, label: &str, from: &str, sent: usize) -> Result<Response> {
    let choice = &val["choices"][0];
    if choice.is_null() || choice["finish_reason"] == "error" || choice["error"].is_object() {
        // Some pass on the trouble of the service behind them as if it were an answer.
        let said = if choice["error"].is_object() {
            choice
        } else {
            val
        };
        let code = said["error"]["code"]
            .as_u64()
            .map(|c| format!(" {c}"))
            .unwrap_or_default();
        bail!(
            "{label} API error{code}: no answer came back: {}",
            super::text::truncate_chars(&error_text(said), 500)
        );
    }
    let msg = &choice["message"];
    let mut blocks = Vec::new();
    let text = content_text(&msg["content"]);
    if !text.trim().is_empty() {
        blocks.push(Block::Text(text.clone()));
    }
    // The service's own notes on the message and on each call; it may want them back.
    let (mut kept, mut kept_calls) = (Map::new(), Map::new());
    for key in [
        "reasoning_content",
        "reasoning",
        "reasoning_details",
        "extra_content",
    ] {
        if !msg[key].is_null() {
            kept.insert(key.into(), msg[key].clone());
        }
    }
    if msg["content"].as_str().is_some_and(|c| c != text) || msg["content"].is_array() {
        kept.insert("content".into(), msg["content"].clone());
    }
    for (i, tc) in msg["tool_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let id = tc["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| new_call_id(i));
        let input = match &tc["function"]["arguments"] {
            Value::String(s) => parse_tool_arguments(s),
            other => other.clone(),
        };
        let extra: Map<String, Value> = tc
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, v)| {
                !matches!(k.as_str(), "id" | "type" | "index" | "function") && !v.is_null()
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !extra.is_empty() {
            kept_calls.insert(id.clone(), Value::Object(extra));
        }
        blocks.push(Block::ToolUse {
            id,
            name: tc["function"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            input,
        });
    }
    let has_calls = blocks.iter().any(|b| matches!(b, Block::ToolUse { .. }));
    let refusal = msg["refusal"].as_str().filter(|r| !r.trim().is_empty());
    let stop = match choice["finish_reason"].as_str().unwrap_or("stop") {
        "length" => Stop::MaxTokens,
        "content_filter" => Stop::Refusal("content_filter".into()),
        _ if has_calls => Stop::ToolUse,
        _ => refusal.map_or(Stop::EndTurn, |r| Stop::Refusal(r.to_owned())),
    };
    // Some servers hand over the whole reply of a reasoning model as its reasoning.
    if blocks.is_empty() && stop == Stop::EndTurn {
        let thought = msg["reasoning_content"]
            .as_str()
            .or(msg["reasoning"].as_str())
            .unwrap_or_default();
        if !thought.trim().is_empty() {
            blocks.push(Block::Text(thought.trim().to_owned()));
            kept.clear();
        }
    }
    let usage = usage_of(&val["usage"], sent, &blocks);
    Ok(Response {
        raw: (!kept.is_empty() || !kept_calls.is_empty())
            .then(|| json!({ "from": from, "message": kept, "calls": kept_calls })),
        blocks,
        stop,
        usage,
        model: val["model"]
            .as_str()
            .filter(|m| !m.is_empty())
            .map_or_else(|| model_of(from), str::to_owned),
        provider: String::new(),
    })
}

/// The model in an origin.
fn model_of(from: &str) -> String {
    from.rsplit(' ').next().unwrap_or_default().to_owned()
}

/// A reply of OpenAI's Responses API.
fn parse_responses(val: &Value, label: &str, from: &str) -> Result<Response> {
    if val["status"] == "failed" || val["error"].is_object() {
        bail!(
            "{label} API error: {}",
            super::text::truncate_chars(&error_text(val), 500)
        );
    }
    let output = val["output"]
        .as_array()
        .with_context(|| format!("{label} sent no answer"))?;
    let (mut blocks, mut refusal) = (Vec::new(), String::new());
    for (i, item) in output.iter().enumerate() {
        match item["type"].as_str() {
            Some("message") => {
                for part in item["content"].as_array().into_iter().flatten() {
                    if let Some(t) = part["text"].as_str().filter(|t| !t.trim().is_empty()) {
                        blocks.push(Block::Text(t.to_owned()));
                    }
                    refusal.push_str(part["refusal"].as_str().unwrap_or_default());
                }
            }
            Some("function_call") => blocks.push(Block::ToolUse {
                id: item["call_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| new_call_id(i)),
                name: item["name"].as_str().unwrap_or_default().to_owned(),
                input: parse_tool_arguments(item["arguments"].as_str().unwrap_or_default()),
            }),
            _ => {}
        }
    }
    let stop = match val["incomplete_details"]["reason"].as_str() {
        Some("max_output_tokens") => Stop::MaxTokens,
        Some(other) => Stop::Refusal(other.to_owned()),
        None if blocks.iter().any(|b| matches!(b, Block::ToolUse { .. })) => Stop::ToolUse,
        None if !refusal.is_empty() => Stop::Refusal(refusal),
        None => Stop::EndTurn,
    };
    Ok(Response {
        raw: Some(json!({ "from": from, "output": output })),
        usage: usage_of(&val["usage"], 0, &blocks),
        blocks,
        stop,
        model: val["model"]
            .as_str()
            .map_or_else(|| model_of(from), str::to_owned),
        provider: String::new(),
    })
}

/// Tool calls that came as text because the server did not recognise them become real ones.
fn with_written_calls(mut r: Response, req: &Request<'_>) -> Response {
    if req.tools.is_empty() || r.stop != Stop::EndTurn || !r.tool_uses().is_empty() {
        return r;
    }
    let known = |n: &str| req.tools.iter().any(|t| t.name == n);
    let Some((before, calls)) = super::workmethod::written_tool_calls(&r.text(), &known) else {
        return r;
    };
    r.blocks.clear();
    if !before.is_empty() {
        r.blocks.push(Block::Text(before));
    }
    for (i, (name, input)) in calls.into_iter().enumerate() {
        r.blocks.push(Block::ToolUse {
            id: new_call_id(i),
            name,
            input,
        });
    }
    // The calls are sent back as calls; the text they were written in would repeat them.
    if let Some(message) = r
        .raw
        .as_mut()
        .and_then(|raw| raw["message"].as_object_mut())
    {
        message.remove("content");
    }
    r.stop = Stop::ToolUse;
    r
}

/// A streamed chat reply, put together into the message it would have been in one piece.
#[derive(Default)]
struct Streamed {
    text: String,
    /// How much of the visible text has been passed on.
    shown: usize,
    notes: Map<String, Value>,
    /// Index given by the server, and the call so far.
    calls: Vec<(Option<u64>, Value)>,
    finish: Option<String>,
    usage: Value,
    model: String,
}

impl Streamed {
    /// Takes one event and returns what it adds to the visible text.
    fn take(&mut self, event: &Value) -> Option<String> {
        if let Some(m) = event["model"].as_str().filter(|m| !m.is_empty()) {
            self.model = m.to_owned();
        }
        if event["usage"].is_object() {
            self.usage = event["usage"].clone();
        }
        let choice = &event["choices"][0];
        if let Some(f) = choice["finish_reason"].as_str() {
            self.finish = Some(f.to_owned());
        }
        let delta = &choice["delta"];
        for key in [
            "reasoning_content",
            "reasoning",
            "reasoning_details",
            "extra_content",
        ] {
            let new = &delta[key];
            match (self.notes.get_mut(key), new) {
                (_, Value::Null) => {}
                (Some(Value::String(s)), Value::String(n)) => s.push_str(n),
                (Some(Value::Array(a)), Value::Array(n)) => a.extend(n.iter().cloned()),
                (Some(old), Value::Object(_)) => merge(old, new),
                _ => {
                    self.notes.insert(key.into(), new.clone());
                }
            }
        }
        for tc in delta["tool_calls"].as_array().into_iter().flatten() {
            self.take_call(tc);
        }
        self.text.push_str(&content_piece(&delta["content"]));
        let all = visible(&self.text);
        let new = all.get(self.shown..).unwrap_or_default().to_owned();
        self.shown = self.shown.max(all.len());
        (!new.is_empty()).then_some(new)
    }

    fn take_call(&mut self, tc: &Value) {
        let index = tc["index"].as_u64();
        let id = tc["id"].as_str().unwrap_or_default();
        let name = tc["function"]["name"].as_str().unwrap_or_default();
        // A named call under another id is a new call, even if its index was used before.
        let same = |c: &Value| name.is_empty() || id.is_empty() || c["id"] == "" || c["id"] == id;
        let at = match self
            .calls
            .iter()
            .rposition(|(i, _)| *i == index)
            .filter(|at| same(&self.calls[*at].1))
        {
            Some(at) => at,
            None => {
                self.calls.push((
                    index,
                    json!({ "id": "", "function": { "name": "", "arguments": "" } }),
                ));
                self.calls.len() - 1
            }
        };
        let call = &mut self.calls[at].1;
        for (k, v) in tc.as_object().into_iter().flatten() {
            if !matches!(k.as_str(), "id" | "type" | "index" | "function") && !v.is_null() {
                call[k.as_str()] = v.clone();
            }
        }
        if !id.is_empty() {
            call["id"] = json!(id);
        }
        // Sent once by most, in every piece by some.
        if call["function"]["name"] != name {
            call["function"]["name"] = json!(format!(
                "{}{name}",
                call["function"]["name"].as_str().unwrap_or_default()
            ));
        }
        match &tc["function"]["arguments"] {
            Value::String(a) => {
                let so_far = call["function"]["arguments"].as_str().unwrap_or_default();
                call["function"]["arguments"] = json!(format!("{so_far}{a}"));
            }
            Value::Null => {}
            whole => call["function"]["arguments"] = whole.clone(),
        }
    }

    fn whole(self) -> Value {
        let mut message = Value::Object(self.notes);
        message["content"] = json!(self.text);
        let calls = self.calls.into_iter().map(|(_, c)| c);
        message["tool_calls"] = calls
            .filter(|c| c["function"]["name"] != "" || c["function"]["arguments"] != "")
            .collect();
        json!({ "model": self.model, "usage": self.usage, "choices": [{ "finish_reason": self.finish, "message": message }] })
    }
}

/// The text in one piece of a stream.
fn content_piece(content: &Value) -> String {
    content
        .as_str()
        .map_or_else(|| content_text(content), str::to_owned)
}

// ── The client ───────────────────────────────────────────────────────────────

impl OpenAi {
    pub fn new(p: &GatewayProvider, model: String, key: String) -> Self {
        let host = reqwest::Url::parse(&p.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            .unwrap_or_default();
        Self {
            client: http(),
            name: p.id.clone(),
            label: p.label.clone(),
            base: p.base_url.trim_end_matches('/').to_owned(),
            host,
            key,
            model,
            vision: p.vision,
            max_out: p.max_out,
        }
    }

    /// The model asked for, or what took its place when it was found to be gone.
    fn current(&self) -> String {
        gateway::current_model(&self.base, &self.model)
    }

    fn speaks_responses(&self) -> bool {
        self.host == "api.openai.com"
    }

    fn sees(&self, model: &str, quirks: &Quirks) -> bool {
        !quirks.blind && self.vision.unwrap_or_else(|| model_sees_images(model))
    }

    fn body(
        &self,
        req: &Request<'_>,
        model: &str,
        quirks: &Quirks,
        once: &Once,
        stream: bool,
    ) -> Value {
        let limits = [Some(self.max_out), quirks.max_out, once.max_out];
        let no_pictures = if once.no_pictures {
            Some("[An image was attached here, but it could not be sent.]")
        } else if !self.sees(model, quirks) {
            Some("[An image was attached here, but this model can't see images. Use read_file, list_windows, browser_text or ask the user instead.]")
        } else {
            None
        };
        let draft = Draft {
            req,
            model,
            host: &self.host,
            origin: origin(&self.base, model),
            quirks,
            room: limits.into_iter().flatten().fold(room_for(req), u32::min),
            no_pictures,
            stream,
        };
        if self.speaks_responses() {
            draft.responses()
        } else {
            draft.chat()
        }
    }

    fn post(&self, body: &Value) -> reqwest::RequestBuilder {
        let path = if self.speaks_responses() {
            "responses"
        } else {
            "chat/completions"
        };
        let rb = self.client.post(format!("{}/{path}", self.base)).json(body);
        if self.key.is_empty() {
            rb
        } else {
            rb.bearer_auth(&self.key)
        }
    }

    /// Sends the request until the server takes it: written its way after a refusal, for the
    /// model that took its place when the one asked for is gone. Returns the model that
    /// answers, how many characters were sent, and the reply.
    async fn exchange(
        &self,
        req: &Request<'_>,
        stream: bool,
    ) -> Result<(String, usize, reqwest::Response)> {
        let mut model = self.current();
        let mut quirks = quirks_of(&origin(&self.base, &model));
        let (mut once, mut replaced) = (Once::default(), false);
        for tries in 0.. {
            let body = self.body(req, &model, &quirks, &once, stream);
            let limit = call_limit(req);
            // A stream ends by itself, or by falling silent.
            let resp = send_with_retry(|| {
                if stream {
                    self.post(&body)
                } else {
                    self.post(&body).timeout(limit)
                }
            })
            .await?;
            let status = resp.status();
            if status.is_success() {
                return Ok((model, body.to_string().len(), resp));
            }
            let said = read_json(resp).await?;
            let text = error_text(&said);
            if !replaced && model_is_gone(status, &text) {
                replaced = true;
                let key = Some(self.key.as_str()).filter(|k| !k.is_empty());
                if let Some(new) =
                    gateway::stand_in(&self.name, Kind::Openai, &self.base, key, &model).await
                {
                    quirks = quirks_of(&origin(&self.base, &new));
                    model = new;
                    continue;
                }
            }
            let refused =
                status.is_client_error() && !matches!(status.as_u16(), 401 | 403 | 408 | 429);
            if refused && tries < 8 && quirks.learn(&text, &body, &mut once) {
                tracing::info!(
                    "{}: {}; asking again its way",
                    self.label,
                    super::text::preview(&text, 200)
                );
                known_quirks()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(origin(&self.base, &model), quirks.clone());
                continue;
            }
            return Err(api_error(&self.label, status, &said));
        }
        unreachable!("the loop above ends by returning")
    }

    fn parse(&self, val: &Value, model: &str, sent: usize) -> Result<Response> {
        let from = origin(&self.base, model);
        if self.speaks_responses() {
            parse_responses(val, &self.label, &from)
        } else {
            parse_chat(val, &self.label, &from, sent)
        }
    }

    async fn in_one_piece(&self, req: &Request<'_>) -> Result<Response> {
        let (model, sent, resp) = self.exchange(req, false).await?;
        self.parse(&read_json(resp).await?, &model, sent)
    }

    async fn as_it_comes(
        &self,
        req: &Request<'_>,
        on_delta: &(dyn for<'d> Fn(&'d str) + Send + Sync),
    ) -> Result<Response> {
        let (model, sent, resp) = self.exchange(req, true).await?;
        let kind = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if !kind.to_ascii_lowercase().contains("event-stream") {
            let r = self.parse(&read_json(resp).await?, &model, sent)?;
            let t = r.text();
            if !t.is_empty() {
                on_delta(&t);
            }
            return Ok(r);
        }
        let mut so_far = Streamed::default();
        // The finished reply, where the last event carries it whole.
        let mut finished: Option<Value> = None;
        let mut events = Events::new(&self.label, resp);
        while let Some(data) = events.next().await? {
            if data == "[DONE]" {
                so_far.finish.get_or_insert_with(|| "stop".into());
                break;
            }
            let Ok(event) = serde_json::from_str::<Value>(&data) else {
                continue;
            };
            if event["error"].is_object() || event["type"] == "error" {
                let code = event["error"]["code"]
                    .as_u64()
                    .map(|c| format!(" {c}"))
                    .unwrap_or_default();
                bail!(
                    "{} API error{code}: {}",
                    self.label,
                    super::text::truncate_chars(&error_text(&event), 500)
                );
            }
            match event["type"].as_str() {
                Some("response.output_text.delta") => {
                    if let Some(t) = event["delta"].as_str().filter(|t| !t.is_empty()) {
                        on_delta(t);
                    }
                }
                Some("response.completed" | "response.incomplete" | "response.failed") => {
                    finished = Some(event["response"].clone())
                }
                _ => {
                    if let Some(t) = so_far.take(&event) {
                        on_delta(&t);
                    }
                }
            }
        }
        if let Some(reply) = finished {
            return self.parse(&reply, &model, sent);
        }
        if so_far.finish.is_none() {
            bail!(
                "{}: connection closed before the answer was complete",
                self.label
            );
        }
        self.parse(&so_far.whole(), &model, sent)
    }
}

#[async_trait]
impl Provider for OpenAi {
    fn name(&self) -> &str {
        &self.name
    }

    fn model(&self) -> String {
        self.current()
    }

    fn sees_images(&self) -> bool {
        let model = self.current();
        self.sees(&model, &quirks_of(&origin(&self.base, &model)))
    }

    async fn complete(&self, req: &Request<'_>) -> Result<Response> {
        Ok(with_written_calls(
            recorded(&self.name, &self.current(), self.in_one_piece(req)).await?,
            req,
        ))
    }

    async fn stream_complete(
        &self,
        req: &Request<'_>,
        on_delta: &(dyn for<'d> Fn(&'d str) + Send + Sync),
    ) -> Result<Response> {
        Ok(with_written_calls(
            recorded(&self.name, &self.current(), self.as_it_comes(req, on_delta)).await?,
            req,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::provider::{Effort, Msg};
    use super::*;

    fn request<'a>(messages: &'a [Msg], tools: &'a [ToolSpec]) -> Request<'a> {
        Request {
            system: "be brief",
            messages,
            tools,
            max_tokens: 16_000,
            effort: Effort::Low,
            agent_model: false,
        }
    }

    fn client(base: &str, model: &str) -> OpenAi {
        let mut p = gateway::presets().remove(0);
        (p.id, p.label, p.base_url, p.vision) = ("test".into(), "Test".into(), base.into(), None);
        OpenAi::new(&p, model.into(), "k".into())
    }

    fn list_dir() -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "list_dir".into(),
            description: "d".into(),
            input_schema: json!({ "type": "object" }),
        }]
    }

    fn picture() -> Image {
        Image {
            media_type: "image/png".into(),
            data_b64: "AA".into(),
        }
    }

    #[test]
    fn arguments_are_read_however_a_server_sends_them() {
        let p = parse_tool_arguments;
        for empty in ["", " ", "{}", "\"\""] {
            assert_eq!(p(empty), json!({}), "{empty}");
        }
        let want = json!({"path": r"C:\Users\me\x.txt"});
        for said in [
            r#"{"path":"C:\\Users\\me\\x.txt"}"#,
            r#"{"path": "C:\Users\me\x.txt"}"#,
            r#""{\"path\":\"C:\\\\Users\\\\me\\\\x.txt\"}""#,
            "```json\n{\"path\":\"C:\\\\Users\\\\me\\\\x.txt\",}\n```",
            r#"{}{"path":"C:\\Users\\me\\x.txt"}"#,
            r#"{"path":"C:\\Users\\me\\x.txt"}{"path":"C:\\Users\\me\\x.txt"}"#,
            r#"{"path":"C:\\Users\\me\\x.txt""#,
        ] {
            assert_eq!(p(said), want, "{said}");
        }
        assert_eq!(
            p("{\"content\": \"line one\nline \"two\" here\", \"append\": True}"),
            json!({"content": "line one\nline \"two\" here", "append": true})
        );
        assert_eq!(p(r#"{"a": [{"b": 1"#), json!({"a": [{"b": 1}]}));
        // Python's spelling, which some models answer in.
        assert_eq!(
            p("{'path': 'C:/Users/me/x.txt', 'append': True, 'note': None}"),
            json!({"path": "C:/Users/me/x.txt", "append": true, "note": null})
        );
        assert_eq!(
            p("{path: 'it\\'s \"here\"',}"),
            json!({"path": "it's \"here\""})
        );
        // Cut off in the middle of a text, or two different calls in one: nothing is guessed.
        for bad in [
            r#"{"path":"a.txt","content":"half of it"#,
            r#"{"path":"a"}{"path":"b"}"#,
            "just words",
            "null",
        ] {
            assert!(!p(bad).is_object(), "{bad} -> {}", p(bad));
        }
    }

    #[test]
    fn calls_are_read_with_odd_arguments_and_missing_ids() {
        for invalid in [json!("{broken"), json!(null), json!([1, 2])] {
            let reply = json!({"choices": [{"finish_reason": "tool_calls", "message": {
                "tool_calls": [{"id": "bad", "function": {"name": "run_shell", "arguments": invalid}}]
            }}]});
            let r = parse_chat(&reply, "Test", "b m", 0).unwrap();
            assert!(
                !r.tool_uses()[0].2.is_object(),
                "malformed arguments cannot become executable defaults"
            );
        }
        let reply = json!({
            "model": "maker/model",
            "choices": [{ "finish_reason": "stop", "message": { "content": "", "tool_calls": [
                { "function": { "name": "list_dir", "arguments": { "path": "E:\\" } } },
                { "id": "c2", "function": { "name": "recall", "arguments": "{\"query\":\"x\"}" } }
            ] } }],
            "usage": { "prompt_tokens": 9, "completion_tokens": 3, "prompt_tokens_details": { "cached_tokens": 4 } }
        });
        let r = parse_chat(&reply, "Test", "b m", 0).unwrap();
        let calls = r.tool_uses();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].2["path"], "E:\\", "object-style arguments kept");
        assert!(calls[0].0.starts_with("call_0_"), "missing id generated");
        assert_eq!(calls[1].0, "c2");
        assert_eq!(
            (r.stop, r.model.as_str(), r.usage.cache_read),
            (Stop::ToolUse, "maker/model", 4)
        );
        assert!(r.raw.is_none(), "nothing to keep");
    }

    #[test]
    fn thinking_is_kept_out_of_the_answer() {
        let say = |content: Value| {
            let reply =
                json!({"choices": [{"finish_reason": "stop", "message": { "content": content }}]});
            parse_chat(&reply, "Test", "b m", 0).unwrap()
        };
        let r = say(json!("<think>should I? yes</think>\n\nYes."));
        assert_eq!(r.text(), "Yes.");
        assert_eq!(
            r.raw.unwrap()["message"]["content"],
            "<think>should I? yes</think>\n\nYes.",
            "the model gets its own words back"
        );
        assert_eq!(say(json!("<think>never finished")).text(), "");
        assert_eq!(
            say(json!([{"type": "thinking", "thinking": []}, {"type": "text", "text": "Yes."}]))
                .text(),
            "Yes."
        );
        assert_eq!(say(json!("plain")).text(), "plain");
        assert_eq!(
            (
                visible("<thi"),
                visible("<think>a"),
                visible("<think>a</think> b"),
                visible("a < b")
            ),
            ("", "", "b", "a < b")
        );
    }

    #[test]
    fn an_error_dressed_as_an_answer_is_an_error() {
        let err = |v: Value| format!("{:#}", parse_chat(&v, "Router", "b m", 0).unwrap_err());
        let down = err(json!({"error": {"code": 502, "message": "Provider returned error"}}));
        assert!(
            down.contains("Router API error 502") && down.contains("Provider returned error"),
            "{down}"
        );
        assert_eq!(
            super::super::failover::classify(&down),
            Some(super::super::failover::Why::Down)
        );
        assert!(err(json!({"choices": []})).contains("no answer"));
    }

    /// What a service attached to its reply goes back to it with the next request, and to nobody else.
    #[test]
    fn notes_go_back_to_where_they_came_from() {
        let gemini = client(
            "https://generativelanguage.googleapis.com/v1beta/openai",
            "gemini-x",
        );
        let home = origin(&gemini.base, "gemini-x");
        let reply = json!({"choices": [{"finish_reason": "tool_calls", "message": {
        "content": null, "reasoning_content": "look first",
        "tool_calls": [
            {"id": "c1", "type": "function", "function": {"name": "list_dir", "arguments": "{}"},
             "extra_content": {"google": {"thought_signature": "sig-1"}}},
            {"id": "c2", "type": "function", "function": {"name": "list_dir", "arguments": "{}"}}
        ]}}]});
        let r = parse_chat(&reply, "Gemini", &home, 0).unwrap();
        let mut messages = vec![Msg::user_text("look"), r.as_msg()];
        let tools = list_dir();
        let write = |c: &OpenAi, messages: &[Msg], q: &Quirks| {
            c.body(
                &request(messages, &tools),
                &c.model,
                q,
                &Once::default(),
                false,
            )
        };

        let body = write(&gemini, &messages, &Quirks::default());
        let said = &body["messages"][2];
        assert_eq!(
            said["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
            "sig-1"
        );
        assert!(
            said["tool_calls"][1].get("extra_content").is_none(),
            "only what was sent"
        );
        assert_eq!(said["reasoning_content"], "look first");
        assert_eq!(
            (
                body["max_tokens"].as_u64(),
                body["reasoning_effort"].as_str()
            ),
            (Some(16_000), Some("low"))
        );

        // Another service gets the words alone.
        let other = write(
            &client("https://api.example.com/v1", "m"),
            &messages,
            &Quirks::default(),
        );
        assert!(other["messages"][2].get("reasoning_content").is_none());
        assert!(other["messages"][2]["tool_calls"][0]
            .get("extra_content")
            .is_none());
        assert!(
            other.get("reasoning_effort").is_none(),
            "not a word it is known to understand"
        );

        // A call that another model made has no signature, and Google insists on one.
        messages[1].raw = None;
        let body = write(&gemini, &messages, &Quirks::default());
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
            NO_SIGNATURE
        );
        assert!(body["messages"][2]["tool_calls"][1]
            .get("extra_content")
            .is_none());
    }

    #[test]
    fn pictures_are_sent_or_said_to_be_missing() {
        let messages = vec![
            Msg {
                role: Role::User,
                blocks: vec![Block::Text("look".into()), Block::Image(picture())],
                raw: None,
            },
            Msg {
                role: Role::User,
                blocks: vec![Block::ToolResult {
                    id: "t".into(),
                    text: String::new(),
                    image: Some(picture()),
                    is_error: false,
                }],
                raw: None,
            },
        ];
        let body = |c: &OpenAi, q: &Quirks| {
            c.body(
                &request(&messages, &[]),
                &c.model,
                q,
                &Once::default(),
                false,
            )["messages"]
                .clone()
        };
        let seeing = client("https://api.example.com/v1", "gemini-9-flash");
        let m = body(&seeing, &Quirks::default());
        assert_eq!(
            m[1]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AA"
        );
        assert_eq!(
            (m[2]["role"].as_str(), m[2]["content"].as_str()),
            (Some("tool"), Some("(no output)"))
        );
        assert_eq!(
            m[3]["content"][1]["type"], "image_url",
            "a tool's picture follows its result"
        );
        for m in [
            body(
                &client("https://api.example.com/v1", "gpt-oss-120b"),
                &Quirks::default(),
            ),
            body(
                &seeing,
                &Quirks {
                    blind: true,
                    ..Default::default()
                },
            ),
        ] {
            assert!(
                m[1]["content"]
                    .as_str()
                    .unwrap()
                    .contains("can't see images"),
                "text-only models are told an image was omitted"
            );
            assert!(!has_pictures(&m));
        }
    }

    #[test]
    fn the_length_a_server_allows_is_read_from_its_refusal() {
        let cases = [
            ("This model's maximum context length is 8192 tokens. However, you requested 16100 tokens (100 in the messages, 16000 in the completion).", Some((8060, true))),
            ("'max_tokens' is too large: 16000. This model's maximum context length is 8192 tokens and your request has 100 input tokens (16000 > 8192 - 100).", Some((8060, true))),
            ("`inputs` tokens + `max_new_tokens` must be <= 8193. given: 100 `inputs` tokens and 16000 `max_new_tokens`", Some((8061, true))),
            ("this endpoint's maximum context length is 131072 tokens. however, you requested about 140000 tokens (124000 of text input, 16000 in the output).", Some((7040, true))),
            ("invalid max_tokens value, the valid range of max_tokens is [1, 8192]", Some((8192, false))),
            ("`max_tokens` must be less than or equal to `8,192`, the maximum value for this model", Some((8192, false))),
            ("max_tokens must be in the range 1 (inclusive) to 4097 (exclusive)", Some((4096, false))),
            ("requires more credits, or fewer max_tokens. you requested up to 16000 tokens, but can only afford 4000", Some((4000, true))),
            ("max_tokens is too large", Some((8000, false))),
            ("This model's maximum context length is 8192 tokens, and your request has 9000 input tokens.", None),
        ];
        for (said, want) in cases {
            assert_eq!(
                allowed_length(&said.to_ascii_lowercase(), 16_000),
                want,
                "{said}"
            );
        }
        assert_eq!(
            numbers("1,048,576 and [1,8192] or 12.5"),
            [1_048_576, 1, 8192, 12, 5]
        );
    }

    #[test]
    fn a_refusal_teaches_what_to_write_instead() {
        let sent = json!({ "max_tokens": 16000, "messages": [{ "content": [{ "type": "image_url", "image_url": {} }] }] });
        let learned = |said: &str| {
            let (mut q, mut once) = (Quirks::default(), Once::default());
            assert!(q.learn(said, &sent, &mut once), "{said}");
            (q, once)
        };
        assert!(
            learned("Function call is missing a thought_signature in functionCall parts.")
                .0
                .signed
        );
        assert_eq!(
            learned("The `reasoning_content` in the thinking mode must be passed back to the API.")
                .0
                .reasoning,
            1
        );
        assert!(
            learned("messages.1.reasoning_content: Extra inputs are not permitted")
                .0
                .plain
        );
        assert!(learned("Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead.").0.completion_tokens);
        assert!(
            learned("Unsupported parameter: 'reasoning_effort' is not supported with this model")
                .0
                .no_effort
        );
        assert!(
            learned("Unknown parameter: stream_options")
                .0
                .no_stream_options
        );
        assert!(learned("System role not supported").0.no_system);
        assert!(
            learned("Unexpected role 'user' after role 'tool'")
                .0
                .reply_first
        );
        assert!(
            learned("Tool call id was call_0_1 but must be a-z, A-Z, 0-9, with a length of 9.")
                .0
                .short_ids
        );
        assert!(
            learned("No endpoints found that support image input")
                .0
                .blind
        );
        assert!(
            learned("unknown variant `image_url`, expected `text`")
                .0
                .blind
        );
        let (q, once) = learned("messages.0: image exceeds 5 MB maximum");
        assert!(
            once.no_pictures && !q.blind,
            "this picture, not every picture"
        );

        let (mut q, mut once) = learned("stream_options is not supported");
        assert!(
            !q.learn("stream_options is not supported", &sent, &mut once),
            "it has been tried"
        );
        assert!(!q.learn(
            "messages: at least one message is required",
            &json!({}),
            &mut once
        ));
    }

    #[test]
    fn openai_gets_its_own_format() {
        let c = client("https://api.openai.com/v1", "gpt-6-luna");
        let reply = json!({
            "id": "r", "status": "completed", "model": "gpt-6-luna-2026",
            "output": [
                { "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "sealed" },
                { "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "Looking." }] },
                { "type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "list_dir", "arguments": "{\"path\":\"E:\\\\\"}" }
            ],
            "usage": { "input_tokens": 10, "output_tokens": 5, "input_tokens_details": { "cached_tokens": 2 } }
        });
        let r = c.parse(&reply, "gpt-6-luna", 0).unwrap();
        assert_eq!(
            (r.text().as_str(), &r.stop, r.usage.cache_read),
            ("Looking.", &Stop::ToolUse, 2)
        );
        assert_eq!(
            r.tool_uses(),
            [(
                "call_1".to_owned(),
                "list_dir".to_owned(),
                json!({ "path": "E:\\" })
            )]
        );
        let result = Block::ToolResult {
            id: "call_1".into(),
            text: "a.txt".into(),
            image: Some(picture()),
            is_error: false,
        };
        let mut messages = vec![
            Msg::user_text("look"),
            r.as_msg(),
            Msg {
                role: Role::User,
                blocks: vec![result],
                raw: None,
            },
        ];
        let tools = list_dir();
        let write = |messages: &[Msg]| {
            c.body(
                &request(messages, &tools),
                "gpt-6-luna",
                &Quirks::default(),
                &Once::default(),
                false,
            )
        };
        let body = write(&messages);
        assert_eq!(
            (body["instructions"].as_str(), body["store"].as_bool()),
            (Some("be brief"), Some(false))
        );
        assert_eq!(
            (
                body["max_output_tokens"].as_u64(),
                body["reasoning"]["effort"].as_str()
            ),
            (Some(16_000), Some("low"))
        );
        assert_eq!(
            (
                body["tools"][0]["name"].as_str(),
                body["tools"][0]["strict"].as_bool()
            ),
            (Some("list_dir"), Some(false))
        );
        assert_eq!(
            body["input"][1]["encrypted_content"], "sealed",
            "its reasoning goes back unopened"
        );
        assert_eq!(body["input"][4]["type"], "function_call_output");
        assert_eq!(body["input"][4]["output"][1]["type"], "input_image");
        // Written by another model: the words and the call, nothing more.
        messages[1].raw = None;
        let body = write(&messages);
        assert_eq!(
            body["input"][1],
            json!({ "role": "assistant", "content": "Looking." })
        );
        assert_eq!(
            (
                body["input"][2]["type"].as_str(),
                body["input"][2]["call_id"].as_str()
            ),
            (Some("function_call"), Some("call_1"))
        );

        let cut = json!({ "status": "incomplete", "incomplete_details": { "reason": "max_output_tokens" }, "output": [] });
        assert_eq!(c.parse(&cut, "m", 0).unwrap().stop, Stop::MaxTokens);
        assert!(c
            .parse(
                &json!({ "status": "failed", "error": { "message": "server had an error" } }),
                "m",
                0
            )
            .is_err());
    }

    #[test]
    fn a_stream_adds_up_to_the_whole_message() {
        let mut s = Streamed::default();
        let mut heard = String::new();
        for event in [
            json!({"model": "m1", "choices": [{"delta": {"role": "assistant", "content": "<thi", "reasoning_content": "a"}}]}),
            json!({"choices": [{"delta": {"content": "nk>hm</think>\n\nHel", "reasoning_content": "b"}}]}),
            json!({"choices": [{"delta": {"content": "lo"}}]}),
            // Two calls under one index, as Gemini sends them; the second comes in pieces.
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "x", "function": {"name": "list_dir", "arguments": "{}"}, "extra_content": {"google": {"thought_signature": "s"}}}]}}]}),
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "y", "function": {"name": "list_dir", "arguments": "{\"path\""}}]}}]}),
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "y", "function": {"name": "list_dir", "arguments": ":\"E:\"}"}}]}}]}),
            json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
            json!({"choices": [], "usage": {"prompt_tokens": 7, "completion_tokens": 2}}),
        ] {
            heard.extend(s.take(&event));
        }
        assert_eq!(heard, "Hello", "the thinking is not read out");
        let r = parse_chat(&s.whole(), "Test", "b m", 0).unwrap();
        assert_eq!(r.text(), "Hello");
        let calls = r.tool_uses();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            (calls[0].0.as_str(), calls[1].1.as_str(), &calls[1].2),
            ("x", "list_dir", &json!({ "path": "E:" }))
        );
        let raw = r.raw.unwrap();
        assert_eq!(
            (
                raw["message"]["reasoning_content"].as_str(),
                raw["calls"]["x"]["extra_content"]["google"]["thought_signature"].as_str()
            ),
            (Some("ab"), Some("s"))
        );
        assert_eq!(
            (r.usage.input, r.usage.output, r.model.as_str()),
            (7, 2, "m1")
        );
    }
}
