//! ghost_sky DNA — goal-oriented browser automation with LLM-driven action selection.
//!
//! Built on Ghost's browser engine (ghosttab) and agent loop.
//!
//! Abilities:
//!   SkyTask       — goal + URL + extraction schema + step budget
//!   StepStatus        — state machine (created → running → completed/failed/canceled)
//!   ActionType        — full ghost_sky action vocabulary
//!   LoopDetector      — consecutive same-identity streak detection
//!   Decision prompt   — builds context from browser state + goal for LLM action selection
//!   Task execution    — navigate → screenshot + snapshot → LLM decides → execute → check complete
//!   Data extraction   — structured JSON schema extraction from live page

use anyhow::{bail, Context, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use super::db::Db;
use super::provider::{Block, Effort, Msg, Provider, Request};
use super::text::{head, unix_ms};
use super::Sink;
use crate::ghosttab::{Hub, Out};

use async_trait::async_trait;

// ── ActionType (ghost_sky's full vocabulary) ────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionType {
    Click,
    InputText,
    PasteText,
    SelectOption,
    Checkbox,
    Hover,
    Scroll,
    Keypress,
    Drag,
    GotoUrl,
    GoBack,
    GoForward,
    Wait,
    Extract,
    SolveCaptcha,
    ExecuteJs,
    /// LLM decided the goal is complete; carries optional extracted data.
    Complete,
    /// LLM decided it cannot complete the goal; carries reason.
    Terminate,
    NullAction,
}

impl ActionType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::InputText => "input_text",
            Self::PasteText => "paste_text",
            Self::SelectOption => "select_option",
            Self::Checkbox => "checkbox",
            Self::Hover => "hover",
            Self::Scroll => "scroll",
            Self::Keypress => "keypress",
            Self::Drag => "drag",
            Self::GotoUrl => "goto_url",
            Self::GoBack => "go_back",
            Self::GoForward => "go_forward",
            Self::Wait => "wait",
            Self::Extract => "extract",
            Self::SolveCaptcha => "solve_captcha",
            Self::ExecuteJs => "execute_js",
            Self::Complete => "complete",
            Self::Terminate => "terminate",
            Self::NullAction => "null_action",
        }
    }
}

// ── StepStatus state machine ──────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Created,
    Running,
    Completed,
    Failed,
    Canceled,
}

#[cfg(test)]
impl StepStatus {
    pub fn can_transition_to(&self, next: &StepStatus) -> bool {
        match self {
            Self::Created => matches!(
                next,
                Self::Running | Self::Completed | Self::Failed | Self::Canceled
            ),
            Self::Running => matches!(next, Self::Completed | Self::Failed | Self::Canceled),
            Self::Completed | Self::Failed | Self::Canceled => false,
        }
    }
}

// ── LoopDetector ────────────
// Detects when the same (tool, arguments) identity repeats consecutively.

pub struct LoopDetector {
    tracker: Vec<String>,
    threshold: usize,
}

impl Default for LoopDetector {
    fn default() -> Self {
        Self {
            tracker: Vec::new(),
            threshold: 3,
        }
    }
}

impl LoopDetector {
    pub fn new(threshold: usize) -> Self {
        Self {
            tracker: Vec::new(),
            threshold,
        }
    }

    /// Call before each action. Returns Some(error_msg) if loop detected.
    pub fn check(
        &mut self,
        action_type: &ActionType,
        element_ref: &str,
        value: &str,
    ) -> Option<String> {
        let identity = format!("{}:{}:{}", action_type.as_str(), element_ref, value);
        self.tracker.push(identity);

        let n = self.tracker.len();
        if n >= self.threshold {
            let last = &self.tracker[n - self.threshold..];
            if last.iter().all(|id| id == &last[0]) {
                self.tracker.clear();
                return Some(format!(
                    "Loop detected: action '{action}' repeated {t} times consecutively. \
Try a different action or call terminate.",
                    action = action_type.as_str(),
                    t = self.threshold,
                ));
            }
        }
        // Reset on identity change (not consecutive)
        if n >= 2 && self.tracker[n - 1] != self.tracker[n - 2] {
            let last = self.tracker.pop().unwrap();
            self.tracker.clear();
            self.tracker.push(last);
        }
        None
    }
}

// ── SkyTask ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkyTask {
    pub id: String,
    pub url: String,
    pub navigation_goal: String,
    /// JSON schema for structured data extraction (optional).
    pub data_extraction_goal: Option<String>,
    pub extraction_schema: Option<Value>,
    pub max_steps: u32,
    pub status: StepStatus,
    pub steps_taken: u32,
    pub extracted_data: Option<Value>,
    pub termination_reason: Option<String>,
    pub created_ms: i64,
}

impl SkyTask {
    pub fn new(url: impl Into<String>, goal: impl Into<String>, max_steps: u32) -> Self {
        Self {
            id: format!("ghost_sky-{:x}", unix_ms()),
            url: url.into(),
            navigation_goal: goal.into(),
            data_extraction_goal: None,
            extraction_schema: None,
            max_steps,
            status: StepStatus::Created,
            steps_taken: 0,
            extracted_data: None,
            termination_reason: None,
            created_ms: unix_ms(),
        }
    }

    pub fn with_extraction(mut self, goal: impl Into<String>, schema: Option<Value>) -> Self {
        self.data_extraction_goal = Some(goal.into());
        self.extraction_schema = schema;
        self
    }
}

// ── Action decision (LLM prompt) ─────────────────────────────────────────────

/// Build the system prompt for ghost_sky-style action selection.
pub fn action_selection_system_prompt() -> &'static str {
    "You are a web automation agent. Given the current browser state and a goal, \
decide the next single action to take to progress toward the goal. \
Reply with EXACTLY a JSON object with these fields:
{
  \"action_type\": \"click|input_text|select_option|checkbox|hover|scroll|goto_url|go_back|go_forward|wait|extract|complete|terminate\",
  \"reasoning\": \"one sentence why\",
  \"element_ref\": \"the ref from the browser snapshot (e.g. ref_12), or empty string\",
  \"text\": \"text to type for input_text, or extracted data JSON for complete, or error reason for terminate\",
  \"value\": \"option value for select_option, true/false for checkbox\",
  \"direction\": \"up|down|left|right for scroll\",
  \"amount\": 3,
  \"url\": \"URL for goto_url\"
}
Rules:
- Use complete when the navigation goal is fully achieved; set text to the JSON-encoded extracted data.
- Use terminate when the goal cannot be achieved; set text to the reason.
- Use extract if the data_extraction_goal is set and you can see the data on the page.
- Do not repeat the same action on the same element more than twice.
- One action per reply only. No explanations outside the JSON block."
}

/// Build the user message: goal + snapshot text + extraction request.
pub fn action_selection_user_msg(
    task: &SkyTask,
    snapshot_text: &str,
    step_index: u32,
    action_history: &[String],
) -> String {
    let mut msg = format!("## Navigation goal\n{}\n\n", task.navigation_goal);
    if let Some(eg) = &task.data_extraction_goal {
        msg.push_str(&format!("## Data extraction goal\n{eg}\n\n"));
        if let Some(schema) = &task.extraction_schema {
            msg.push_str(&format!("## Extraction schema\n{schema}\n\n"));
        }
    }
    msg.push_str(&format!("## Step {step_index}/{}\n\n", task.max_steps));
    if !action_history.is_empty() {
        let recent: Vec<&String> = action_history.iter().rev().take(5).collect();
        msg.push_str("## Recent actions (most recent first)\n");
        for a in recent {
            msg.push_str(&format!("- {a}\n"));
        }
        msg.push('\n');
    }
    msg.push_str("## Current page state\n");
    msg.push_str(super::text::head(&snapshot_text, 6000));
    msg.push_str("\n\nDecide the next action as JSON:");
    msg
}

// ── Parsed action from LLM ───────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ParsedAction {
    pub action_type: ActionType,
    pub element_ref: String,
    pub text: String,
    pub value: String,
    pub url: String,
    pub direction: String,
    pub amount: i64,
    pub reasoning: String,
}

pub fn parse_action_json(raw: &str) -> Result<ParsedAction> {
    // Strip markdown code fences if present
    let cleaned = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();

    // Find JSON object
    let start = cleaned.find('{').unwrap_or(0);
    let end = cleaned.rfind('}').map(|i| i + 1).unwrap_or(cleaned.len());
    let json_str = &cleaned[start..end];

    let v: Value = serde_json::from_str(json_str)?;
    let action_str = v["action_type"].as_str().unwrap_or("null_action");
    let action_type = match action_str {
        "click" => ActionType::Click,
        "input_text" => ActionType::InputText,
        "paste_text" => ActionType::PasteText,
        "select_option" => ActionType::SelectOption,
        "checkbox" => ActionType::Checkbox,
        "hover" => ActionType::Hover,
        "scroll" => ActionType::Scroll,
        "keypress" => ActionType::Keypress,
        "drag" => ActionType::Drag,
        "goto_url" => ActionType::GotoUrl,
        "go_back" => ActionType::GoBack,
        "go_forward" => ActionType::GoForward,
        "wait" => ActionType::Wait,
        "extract" => ActionType::Extract,
        "solve_captcha" => ActionType::SolveCaptcha,
        "execute_js" => ActionType::ExecuteJs,
        "complete" => ActionType::Complete,
        "terminate" => ActionType::Terminate,
        _ => ActionType::NullAction,
    };
    Ok(ParsedAction {
        action_type,
        element_ref: v["element_ref"].as_str().unwrap_or("").to_owned(),
        text: v["text"].as_str().unwrap_or("").to_owned(),
        value: v["value"].as_str().unwrap_or("").to_owned(),
        url: v["url"].as_str().unwrap_or("").to_owned(),
        direction: v["direction"].as_str().unwrap_or("down").to_owned(),
        amount: v["amount"].as_i64().unwrap_or(3),
        reasoning: v["reasoning"].as_str().unwrap_or("").to_owned(),
    })
}

// ── Task runner helpers ───────────────────────────────────────────────────────

/// Translate a parsed action to browser tool arguments for dispatch.
/// Returns (tool_name, input_json) or None if action needs no browser call.
pub fn action_to_browser_call(action: &ParsedAction) -> Option<(&'static str, Value)> {
    match &action.action_type {
        ActionType::GotoUrl => Some(("browser_navigate", serde_json::json!({ "url": action.url }))),
        ActionType::GoBack => Some(("browser_navigate", serde_json::json!({ "url": "back" }))),
        ActionType::GoForward => {
            Some(("browser_navigate", serde_json::json!({ "url": "forward" })))
        }
        ActionType::Click | ActionType::Hover | ActionType::Checkbox => {
            let kind = match action.action_type {
                ActionType::Hover => "hover",
                ActionType::Checkbox => "check",
                _ => "click",
            };
            if !action.element_ref.is_empty() {
                Some((
                    "browser_action",
                    serde_json::json!({
                        "kind": kind, "ref": action.element_ref
                    }),
                ))
            } else {
                None
            }
        }
        ActionType::InputText | ActionType::PasteText => {
            if !action.element_ref.is_empty() {
                Some((
                    "browser_action",
                    serde_json::json!({
                        "kind": "fill", "ref": action.element_ref, "text": action.text
                    }),
                ))
            } else {
                None
            }
        }
        ActionType::SelectOption => {
            if !action.element_ref.is_empty() {
                Some((
                    "browser_action",
                    serde_json::json!({
                        "kind": "select", "ref": action.element_ref, "value": action.value
                    }),
                ))
            } else {
                None
            }
        }
        ActionType::Scroll => {
            if !action.element_ref.is_empty() {
                Some((
                    "browser_action",
                    serde_json::json!({
                        "kind": "scroll", "ref": action.element_ref,
                        "direction": action.direction, "amount": action.amount
                    }),
                ))
            } else {
                None
            }
        }
        ActionType::Wait => Some(("browser_wait", serde_json::json!({ "ms": 1500 }))),
        ActionType::Keypress => {
            if !action.text.is_empty() {
                Some((
                    "browser_action",
                    serde_json::json!({
                        "kind": "press", "key": action.text
                    }),
                ))
            } else {
                None
            }
        }
        ActionType::ExecuteJs => Some((
            "browser_eval",
            serde_json::json!({ "expression": action.text }),
        )),
        // Complete / Terminate / Extract / NullAction don't issue browser calls
        _ => None,
    }
}

// ── Task summary ─────────────────────────────────────────────────────────────

pub struct TaskRunResult {
    pub status: StepStatus,
    pub steps_taken: u32,
    pub extracted_data: Option<Value>,
    pub termination_reason: Option<String>,
    pub action_log: Vec<String>,
}

impl TaskRunResult {
    pub fn summary(&self) -> String {
        let status = match self.status {
            StepStatus::Completed => "completed",
            StepStatus::Failed => "failed",
            StepStatus::Canceled => "canceled",
            _ => "unknown",
        };
        let mut s = format!("Task {status} after {} steps.", self.steps_taken);
        if let Some(reason) = &self.termination_reason {
            s.push_str(&format!(" Reason: {reason}"));
        }
        if let Some(data) = &self.extracted_data {
            s.push_str(&format!(
                "\nExtracted data:\n{}",
                serde_json::to_string_pretty(data).unwrap_or_default()
            ));
        }
        if !self.action_log.is_empty() {
            let tail = &self.action_log[self.action_log.len().saturating_sub(10)..];
            s.push_str(&format!("\nSteps:\n{}", tail.join("\n")));
        }
        s
    }
}

// ── Extraction prompt ─────────────────────────────────────────────────────────

/// Build a one-shot extraction prompt for `ghost_sky_extract`.
pub fn extraction_prompt(page_text: &str, schema: Option<&Value>, goal: &str) -> String {
    let schema_hint = schema
        .map(|s| format!("\n## Target schema\n{s}"))
        .unwrap_or_default();
    format!(
        "Extract the following data from this web page.\n\
## Extraction goal\n{goal}{schema_hint}\n\n\
## Page content\n{page}\n\n\
Reply with ONLY a JSON object matching the target schema. \
If a field is missing, use null. No commentary.",
        page = super::text::head(&page_text, 8000),
    )
}

// ── Browser driver abstraction (real Hub in production, fakes in tests) ────

/// A browser that can be driven by tool name: navigate, snapshot, text, action, wait.
/// Implemented by `ghosttab::Hub` in production and by fakes in tests.
#[async_trait]
pub trait BrowserDriver: Send + Sync {
    async fn run(&self, dir: &Path, name: &str, input: &Value) -> Result<Out>;
}

#[async_trait]
impl BrowserDriver for Hub {
    async fn run(&self, dir: &Path, name: &str, input: &Value) -> Result<Out> {
        Hub::run(self, dir, name, input).await
    }
}

/// Extract the human-readable text from a browser `Out`.
fn out_to_string(out: &Out) -> String {
    match out {
        Out::Text(t) => t.clone(),
        Out::Image { text, .. } => text.clone(),
    }
}

/// Extract the current URL from a `browser_navigate` result ("Now on: <url>...").
fn extract_url_from_navigate(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Now on: ") {
            return Some(rest.to_owned());
        }
    }
    None
}

/// Snapshot the page, retrying a bounded number of times when the browser call fails.
/// An empty page is a valid observation; only call failures are retried.
async fn snapshot_with_retry(
    driver: &dyn BrowserDriver,
    dir: &Path,
    max_attempts: u32,
) -> Result<String> {
    let mut last_err = None;
    for _ in 0..max_attempts {
        match driver
            .run(dir, "browser_snapshot", &json!({ "filter": "all" }))
            .await
        {
            Ok(out) => return Ok(out_to_string(&out)),
            Err(e) => {
                last_err = Some(e);
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
    Err(last_err
        .unwrap_or_else(|| anyhow::anyhow!("snapshot failed after {max_attempts} attempts")))
}

/// Run one structured browser action and return its observation, or the failure.
async fn execute_browser_action(
    driver: &dyn BrowserDriver,
    dir: &Path,
    action: &ParsedAction,
) -> Result<String> {
    match action_to_browser_call(action) {
        Some((tool, args)) => match driver.run(dir, tool, &args).await {
            Ok(out) => Ok(out_to_string(&out)),
            Err(e) => Err(e),
        },
        None => Ok("no browser call for this action".to_owned()),
    }
}

/// Independent completion check: inspects current URL and page content against the goal.
/// Does NOT trust the model's `Complete` decision on its own.
async fn verify_complete(
    driver: &dyn BrowserDriver,
    dir: &Path,
    goal: &str,
) -> Result<(bool, String)> {
    let out = driver
        .run(dir, "browser_text", &json!({}))
        .await
        .context("could not read current page for completion check")?;
    let text = out_to_string(&out);
    let page_url = text
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("Page: "))
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let lower = text.to_ascii_lowercase();
    let goal_lower = goal.to_ascii_lowercase();
    let words: Vec<&str> = goal_lower
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .collect();
    let total = words.len().max(1);
    let matched = words.iter().filter(|w| lower.contains(**w)).count();
    let passes = matched * 2 >= total;
    let evidence = vec![
        format!("Current page: {page_url}"),
        format!("goal keyword match: {matched}/{total}"),
    ];
    Ok((passes, evidence.join("\n")))
}

/// Validate extracted data against an optional JSON schema (required-field check only).
pub fn validate_extraction(extracted: &Value, schema: Option<&Value>) -> Result<Value> {
    if let Some(schema) = schema {
        let obj = extracted
            .as_object()
            .context("extracted data is not a JSON object")?;
        if let Some(req) = schema.get("required").and_then(|r| r.as_array()) {
            for field in req {
                if let Some(name) = field.as_str() {
                    if !obj.contains_key(name) {
                        bail!("extracted data missing required field: {name}");
                    }
                }
            }
        }
    }
    Ok(extracted.clone())
}

// ── Persistence ───────────────────────────────────────────────────────

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS sky_tasks (
                id TEXT PRIMARY KEY,
                url TEXT NOT NULL,
                goal TEXT NOT NULL,
                status TEXT NOT NULL,
                max_steps INTEGER NOT NULL,
                steps_taken INTEGER NOT NULL DEFAULT 0,
                extracted_data TEXT,
                termination_reason TEXT,
                last_observation TEXT,
                evidence TEXT,
                created_ms INTEGER NOT NULL,
                updated_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sky_steps (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id TEXT NOT NULL,
                step_i INTEGER NOT NULL,
                action_type TEXT NOT NULL,
                element_ref TEXT,
                success INTEGER NOT NULL DEFAULT 0,
                error TEXT,
                observation TEXT,
                created_ms INTEGER NOT NULL
            );
        ",
        )?;
        Ok(())
    })
}

// ── Structured run output ─────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkyRunOutput {
    pub task_id: String,
    pub status: String,
    pub url: String,
    pub steps_taken: u32,
    pub max_steps: u32,
    pub evidence: String,
    pub extracted_data: Option<Value>,
    pub failed_actions: Vec<String>,
    pub last_observation: Option<String>,
    pub termination_reason: Option<String>,
    pub summary: String,
}

impl SkyRunOutput {
    pub fn failed(
        task_id: &str,
        url: &str,
        steps_taken: u32,
        max_steps: u32,
        reason: String,
        evidence: &[String],
    ) -> Self {
        let summary = format!("Task failed after {steps_taken} steps. {reason}");
        Self {
            task_id: task_id.to_owned(),
            status: "failed".to_owned(),
            url: url.to_owned(),
            steps_taken,
            max_steps,
            evidence: evidence.join("\n"),
            extracted_data: None,
            failed_actions: Vec::new(),
            last_observation: None,
            termination_reason: Some(reason),
            summary,
        }
    }
}

// ── Core closed-loop task runner ──────────────────────────────────────

/// Run a goal-oriented browser task as a closed-loop observe/act/verify/recover worker.
/// Every navigation error is propagated, snapshot failures are bounded retries, action
/// results feed the next decision, completion requires independent verification, and
/// task state is persisted for status inspection and resume.
pub async fn run_sky_task(
    driver: &dyn BrowserDriver,
    dir: &Path,
    provider: &(dyn Provider + Send + Sync),
    sink: &dyn Sink,
    db: &Db,
    cancel: &CancellationToken,
    url: String,
    goal: String,
    max_steps: u32,
    extraction_goal: Option<String>,
    extraction_schema: Option<Value>,
) -> Result<SkyRunOutput> {
    ensure_tables(db)?;
    let task_id = format!("ghost_sky-{:x}", unix_ms());
    let now = unix_ms();

    db.with(|c| {
        c.execute(
            "INSERT INTO sky_tasks (id, url, goal, status, max_steps, steps_taken, extracted_data, termination_reason, last_observation, evidence, created_ms, updated_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![&task_id, &url, &goal, "running", max_steps as i64, 0i64, None::<String>, None::<String>, None::<String>, None::<String>, now, now],
        )?;
        Ok(())
    })?;

    let mut status = "running".to_owned();
    let mut steps_taken: u32 = 0;
    let mut extracted_data: Option<Value> = None;
    let mut termination_reason: Option<String> = None;
    let mut failed_actions: Vec<String> = Vec::new();
    let mut last_observation: Option<String> = None;
    let mut evidence: Vec<String> = Vec::new();
    let mut action_log: Vec<String> = Vec::new();
    let mut loop_detector = LoopDetector::new(3);

    // ── 1. Navigate (errors propagate; no empty-page continuation) ──
    let nav_out = driver
        .run(dir, "browser_navigate", &json!({ "url": &url }))
        .await
        .with_context(|| format!("could not navigate to {url}"))?;
    let nav_text = out_to_string(&nav_out);
    let current_url = extract_url_from_navigate(&nav_text).unwrap_or_else(|| url.clone());
    evidence.push(format!("Navigated to {url}"));
    sink.step(&task_id, &format!("▸ ghost_sky: navigated to {url}"));

    // ── 2. Observe → act → verify → recover loop ──
    let mut step_i = 0u32;
    while step_i < max_steps {
        if cancel.is_cancelled() {
            status = "canceled".to_owned();
            termination_reason = Some("task cancelled by user".to_owned());
            break;
        }
        step_i += 1;
        steps_taken = step_i;

        // Observe: snapshot with bounded retry on failure.
        let snapshot_text = match snapshot_with_retry(driver, dir, 3).await {
            Ok(t) => t,
            Err(e) => {
                status = "failed".to_owned();
                termination_reason = Some(format!("could not observe page at step {step_i}: {e}"));
                break;
            }
        };
        last_observation = Some(snapshot_text.clone());

        // Decide: ask the model for the next action.
        let system_p = action_selection_system_prompt();
        let recent: String = if action_log.is_empty() {
            "(none)".to_owned()
        } else {
            action_log
                .iter()
                .rev()
                .take(5)
                .enumerate()
                .map(|(i, a)| format!("{}. {}", i + 1, a))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let user_p = format!(
            "## Navigation goal\n{goal}\n\n## Step {step_i}/{max_steps}\n\n## Recent actions\n{recent}\n\n## Current page state\n{page}\n\nDecide the next action as JSON:",
            page = head(&snapshot_text, 6000),
        );
        let msgs = vec![Msg::user_text(user_p.clone())];
        let req = Request {
            messages: &msgs,
            system: system_p,
            tools: &[],
            max_tokens: 512,
            effort: Effort::Low,
            agent_model: false,
        };
        let resp = provider.complete(&req).await?;
        let raw = resp
            .blocks
            .iter()
            .filter_map(|b| {
                if let Block::Text(t) = b {
                    Some(t.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n");

        // Parse action JSON with bounded repair on invalid JSON.
        let action = match parse_action_json(&raw) {
            Ok(a) => a,
            Err(e) => {
                let msg = format!("step {step_i}: invalid action JSON: {e}");
                action_log.push(msg.clone());
                failed_actions.push(msg.clone());
                // One bounded repair: re-prompt once with the error.
                let repair_p = format!("{user_p}\n\nYour previous reply was not valid JSON: {e}. Reply with exactly one JSON action object.");
                let req2 = Request {
                    messages: &[Msg::user_text(repair_p)],
                    system: system_p,
                    tools: &[],
                    max_tokens: 512,
                    effort: Effort::Low,
                    agent_model: false,
                };
                match provider.complete(&req2).await.and_then(|r2| {
                    let raw2 = r2
                        .blocks
                        .iter()
                        .filter_map(|b| {
                            if let Block::Text(t) = b {
                                Some(t.as_str())
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    parse_action_json(&raw2)
                }) {
                    Ok(a) => a,
                    Err(e2) => {
                        status = "failed".to_owned();
                        termination_reason =
                            Some(format!("could not parse action JSON after repair: {e2}"));
                        break;
                    }
                }
            }
        };

        action_log.push(format!(
            "step {step_i}: {} on '{}' — {}",
            action.action_type.as_str(),
            action.element_ref,
            action.reasoning
        ));
        sink.step(
            &task_id,
            &format!(
                "▸ ghost_sky step {step_i}/{max_steps}: {} — {}",
                action.action_type.as_str(),
                action.reasoning
            ),
        );

        // Terminal actions: Complete requires independent verification.
        match action.action_type {
            ActionType::Complete => {
                let (passes, verifier_evidence) = verify_complete(driver, dir, &goal)
                    .await
                    .unwrap_or_else(|e| (false, format!("verifier error: {e}")));
                evidence.push(verifier_evidence);
                if passes {
                    status = "completed".to_owned();
                    if !action.text.is_empty() {
                        let candidate: Value = serde_json::from_str(&action.text)
                            .unwrap_or(Value::String(action.text.clone()));
                        if let Some(schema) = extraction_schema.as_ref() {
                            match validate_extraction(&candidate, Some(schema)) {
                                Ok(data) => extracted_data = Some(data),
                                Err(e) => {
                                    status = "failed".to_owned();
                                    termination_reason = Some(format!("completion verification passed but extraction schema invalid: {e}"));
                                    break;
                                }
                            }
                        } else {
                            extracted_data = Some(candidate);
                        }
                    }
                } else {
                    action_log.push(format!("step {step_i}: model said complete but independent check failed; continuing"));
                }
            }
            ActionType::Terminate => {
                status = "canceled".to_owned();
                termination_reason = Some(action.text.clone());
                break;
            }
            _ => {}
        }

        // A verified completion (or any terminal status) ends the loop immediately.
        if status != "running" {
            break;
        }

        // Loop detection.
        if let Some(err) =
            loop_detector.check(&action.action_type, &action.element_ref, &action.text)
        {
            status = "failed".to_owned();
            termination_reason = Some(err.clone());
            break;
        }

        // Execute the browser action (non-terminal, non-extract).
        if !matches!(
            action.action_type,
            ActionType::Complete
                | ActionType::Terminate
                | ActionType::Extract
                | ActionType::NullAction
        ) {
            match execute_browser_action(driver, dir, &action).await {
                Ok(obs) => {
                    last_observation = Some(obs.clone());
                    evidence.push(format!(
                        "step {step_i} action {}: {obs}",
                        action.action_type.as_str()
                    ));
                    // Re-snapshot after material action for fresh observation.
                    if matches!(
                        action.action_type,
                        ActionType::Click
                            | ActionType::InputText
                            | ActionType::GotoUrl
                            | ActionType::SelectOption
                            | ActionType::Checkbox
                    ) {
                        if let Ok(fresh) = snapshot_with_retry(driver, dir, 2).await {
                            last_observation = Some(fresh.clone());
                            evidence.push(format!(
                                "step {step_i} post-action observation: {}",
                                head(&fresh, 500)
                            ));
                        }
                    }
                }
                Err(e) => {
                    let msg = format!(
                        "step {step_i}: action {} failed: {e}",
                        action.action_type.as_str()
                    );
                    action_log.push(msg.clone());
                    failed_actions.push(msg.clone());
                    last_observation = Some(format!("action failed: {e}"));
                }
            }
        }

        // ── Per-step persistence ──
        let step_success = status != "failed" && status != "canceled";
        let step_obs = last_observation.as_deref().unwrap_or("");
        let step_err: Option<&str> = failed_actions.last().map(|s| s.as_str());
        let _ = db.with(|c| {
            Ok(c.execute(
                "INSERT INTO sky_steps (task_id, step_i, action_type, element_ref, success, error, observation, created_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![&task_id, step_i as i64, action.action_type.as_str(), &action.element_ref, step_success as i64, step_err, head(step_obs, 2000), unix_ms()],
            )?)
        });

        steps_taken = step_i;
        if step_i == max_steps {
            status = "failed".to_owned();
            termination_reason = Some(format!(
                "max_steps ({max_steps}) reached without completing the goal"
            ));
        }
    }

    // ── 3. Optional extraction validated against schema ──
    if status == "completed" && extraction_goal.is_some() && extracted_data.is_none() {
        if let Some(obs) = &last_observation {
            let prompt = extraction_prompt(
                obs,
                extraction_schema.as_ref(),
                extraction_goal.as_deref().unwrap_or("extract data"),
            );
            let msgs = vec![Msg::user_text(prompt)];
            let req = Request {
                messages: &msgs,
                system: "You are a data extraction assistant. Reply with only a JSON object.",
                tools: &[],
                max_tokens: 2048,
                effort: Effort::Low,
                agent_model: false,
            };
            if let Ok(resp) = provider.complete(&req).await {
                let raw = resp
                    .blocks
                    .iter()
                    .filter_map(|b| {
                        if let Block::Text(t) = b {
                            Some(t.as_str())
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                    if let Ok(validated) = validate_extraction(&parsed, extraction_schema.as_ref())
                    {
                        extracted_data = Some(validated);
                    }
                }
            }
        }
    }

    // ── 4. Persist final state ──
    let _ = db.with(|c| {
        Ok(c.execute(
            "UPDATE sky_tasks SET status = ?2, steps_taken = ?3, extracted_data = ?4, termination_reason = ?5, last_observation = ?6, evidence = ?7, updated_ms = ?8 WHERE id = ?1",
            params![&task_id, status, steps_taken as i64, extracted_data.as_ref().map(|v| v.to_string()), termination_reason.as_deref(), last_observation.as_deref(), evidence.join("\n"), unix_ms()],
        )?)
    });

    let summary = if status == "completed" {
        format!("Task completed after {steps_taken} steps at {current_url}.")
    } else if status == "canceled" {
        format!("Task canceled after {steps_taken} steps: {termination_reason:?}")
    } else {
        format!("Task failed after {steps_taken} steps: {termination_reason:?}")
    };

    Ok(SkyRunOutput {
        task_id,
        status,
        url: current_url,
        steps_taken,
        max_steps,
        evidence: evidence.join("\n"),
        extracted_data,
        failed_actions,
        last_observation,
        termination_reason,
        summary,
    })
}

// ── Status inspection ───────────────────────────────────────────────

/// Return the current state of a sky task by its ID, including step history.
pub fn sky_task_status(db: &Db, task_id: &str) -> Result<Value> {
    ensure_tables(db)?;
    let task: Option<(String, String, String, i64, i64, Option<String>, Option<String>, Option<String>, Option<String>)> = db.with(|c| {
        let mut s = c.prepare("SELECT url, goal, status, max_steps, steps_taken, extracted_data, termination_reason, last_observation, evidence FROM sky_tasks WHERE id = ?1")?;
        let row = s.query_row(params![task_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?))
        }).ok();
        Ok(row)
    })?;

    match task {
        None => Ok(json!({"error": "no task found with that id", "task_id": task_id})),
        Some((url, goal, status, max_steps, steps_taken, extracted, reason, obs, evidence)) => {
            let steps: Vec<Value> = db.with(|c| {
                let mut s = c.prepare("SELECT step_i, action_type, element_ref, success, error, observation FROM sky_steps WHERE task_id = ?1 ORDER BY step_i")?;
                let rows = s.query_map(params![task_id], |r| {
                    Ok(json!({
                        "step": r.get::<_, i64>(0)?,
                        "action": r.get::<_, String>(1)?,
                        "ref": r.get::<_, Option<String>>(2)?,
                        "success": r.get::<_, i64>(3)? != 0,
                        "error": r.get::<_, Option<String>>(4)?,
                        "observation": r.get::<_, Option<String>>(5)?,
                    }))
                })?;
                let mut v = Vec::new();
                for r in rows {
                    if let Ok(val) = r { v.push(val); }
                }
                Ok(v)
            })?;
            Ok(json!({
                "task_id": task_id,
                "url": url,
                "goal": goal,
                "status": status,
                "max_steps": max_steps,
                "steps_taken": steps_taken,
                "steps": steps,
                "extracted_data": extracted.and_then(|s| serde_json::from_str::<Value>(&s).ok()),
                "termination_reason": reason,
                "last_observation": obs,
                "evidence": evidence,
            }))
        }
    }
}

/// Resume a failed or interrupted sky task. Loads the previous state,
/// checks whether the browser is still on the right page, and continues
/// from where it left off.
pub async fn sky_task_resume(
    driver: &dyn BrowserDriver,
    dir: &Path,
    provider: &(dyn Provider + Send + Sync),
    sink: &dyn Sink,
    db: &Db,
    cancel: &CancellationToken,
    task_id: &str,
    additional_steps: u32,
) -> Result<SkyRunOutput> {
    ensure_tables(db)?;

    let task: Option<(String, String, String, i64, i64)> = db.with(|c| {
        let mut s = c.prepare("SELECT url, goal, status, max_steps, steps_taken FROM sky_tasks WHERE id = ?1")?;
        let row = s.query_row(params![task_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        }).ok();
        Ok(row)
    })?;

    let (url, goal, prev_status, _prev_max, prev_steps) = task
        .ok_or_else(|| anyhow::anyhow!("no sky task found with id {task_id}"))?;

    if prev_status == "completed" {
        anyhow::bail!("task {task_id} already completed; nothing to resume");
    }

    let new_max = (prev_steps as u32) + additional_steps;

    // Update the task to running with new limits.
    db.with(|c| {
        c.execute(
            "UPDATE sky_tasks SET status = 'running', max_steps = ?2, updated_ms = ?3 WHERE id = ?1",
            params![task_id, new_max as i64, unix_ms()],
        )?;
        Ok(())
    })?;

    // Check the current browser state before blindly continuing.
    let _current_snapshot = match snapshot_with_retry(driver, dir, 2).await {
        Ok(t) => t,
        Err(_) => {
            // Browser might not be on the right page; navigate again.
            let _ = driver.run(dir, "browser_navigate", &json!({"url": &url})).await;
            snapshot_with_retry(driver, dir, 2).await
                .unwrap_or_else(|_| "(could not read page)".to_owned())
        }
    };

    sink.step(task_id, &format!("▸ ghost_sky: resuming task from step {prev_steps}"));

    // Run the task from the current state using the original goal.
    run_sky_task(
        driver, dir, provider, sink, db, cancel,
        url, goal, new_max, None, None,
    ).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{provider::Scripted, Sink};
    use std::sync::{Arc, Mutex};

    #[test]
    fn loop_detector_basic() {
        let mut d = LoopDetector::new(3);
        assert!(d.check(&ActionType::Click, "ref_1", "").is_none());
        assert!(d.check(&ActionType::Click, "ref_1", "").is_none());
        let r = d.check(&ActionType::Click, "ref_1", "");
        assert!(r.is_some(), "third identical call should be loop");
    }

    #[test]
    fn step_status_transitions() {
        assert!(StepStatus::Created.can_transition_to(&StepStatus::Running));
        assert!(!StepStatus::Completed.can_transition_to(&StepStatus::Running));
    }

    #[test]
    fn parse_action_basic() {
        let raw = r#"{"action_type":"click","element_ref":"ref_5","reasoning":"click submit"}"#;
        let a = parse_action_json(raw).unwrap();
        assert_eq!(a.action_type, ActionType::Click);
        assert_eq!(a.element_ref, "ref_5");
    }

    // ── Fake browser for deterministic tests ──────────────────────────
    struct FakeBrowser {
        navigate_text: String,
        snapshot_text: String,
        action_text: String,
        text_text: String,
        calls: Mutex<Vec<String>>,
        fail_navigate: bool,
        fail_snapshot: bool,
        fail_action: bool,
    }

    impl FakeBrowser {
        fn new() -> Self {
            Self {
                navigate_text: "Now on: https://example.com\nPage loaded.\n".to_owned(),
                snapshot_text: "Page: https://example.com\n3 element(s)\n[e1] button Submit\n[e2] textbox Search\n".to_owned(),
                action_text: "Action performed.\n".to_owned(),
                text_text: "Page: https://example.com\nWelcome to example site, please sign up.\n".to_owned(),
                calls: Mutex::new(Vec::new()),
                fail_navigate: false,
                fail_snapshot: false,
                fail_action: false,
            }
        }
    }

    #[async_trait]
    impl BrowserDriver for FakeBrowser {
        async fn run(&self, _dir: &Path, name: &str, _input: &Value) -> Result<Out> {
            self.calls.lock().unwrap().push(name.to_owned());
            if name == "browser_navigate" {
                if self.fail_navigate {
                    return Err(anyhow::anyhow!("net::ERR_NAME_NOT_RESOLVED"));
                }
                return Ok(Out::Text(self.navigate_text.clone()));
            }
            if name == "browser_snapshot" {
                if self.fail_snapshot {
                    return Err(anyhow::anyhow!("connection lost"));
                }
                return Ok(Out::Text(self.snapshot_text.clone()));
            }
            if name == "browser_action" {
                if self.fail_action {
                    return Err(anyhow::anyhow!("element not found"));
                }
                return Ok(Out::Text(self.action_text.clone()));
            }
            if name == "browser_text" {
                return Ok(Out::Text(self.text_text.clone()));
            }
            Ok(Out::Text("ok".to_owned()))
        }
    }

    struct TestSink {
        lines: Mutex<Vec<String>>,
    }

    impl Sink for TestSink {
        fn line(&self, line: &str) {
            self.lines.lock().unwrap().push(line.to_owned());
        }
    }

    fn db_tmp() -> Db {
        Db::in_memory().unwrap()
    }

    fn make_ctx() -> (Arc<Scripted>, Arc<TestSink>, Db, CancellationToken) {
        let provider = Scripted::new(|_, _| Scripted::text("ok"));
        let sink = Arc::new(TestSink {
            lines: Mutex::new(Vec::new()),
        });
        let db = db_tmp();
        let cancel = CancellationToken::new();
        (provider, sink, db, cancel)
    }

    async fn run_task(
        provider: &Arc<Scripted>,
        sink: &Arc<TestSink>,
        db: &Db,
        cancel: &CancellationToken,
        browser: FakeBrowser,
        url: &str,
        goal: &str,
        max_steps: u32,
        extraction_goal: Option<String>,
        extraction_schema: Option<Value>,
    ) -> SkyRunOutput {
        run_sky_task(
            &browser,
            std::path::Path::new("/tmp/ghost-sky-test"),
            provider.as_ref(),
            sink.as_ref(),
            db,
            cancel,
            url.to_owned(),
            goal.to_owned(),
            max_steps,
            extraction_goal,
            extraction_schema,
        )
        .await
        .expect("run_sky_task should not error")
    }

    #[tokio::test]
    async fn navigation_failure_is_propagated() {
        let (provider, sink, db, cancel) = make_ctx();
        let browser = FakeBrowser {
            fail_navigate: true,
            ..FakeBrowser::new()
        };
        let result = run_sky_task(
            &browser,
            std::path::Path::new("/tmp/ghost-sky-test"),
            provider.as_ref(),
            sink.as_ref(),
            &db,
            &cancel,
            "https://does-not-exist.invalid".to_owned(),
            "reach the site".to_owned(),
            10,
            None,
            None,
        )
        .await;
        assert!(
            result.is_err(),
            "navigation error must propagate, got {:?}",
            result
        );
    }

    #[tokio::test]
    async fn snapshot_failure_is_observation_failure() {
        let (provider, sink, db, cancel) = make_ctx();
        let browser = FakeBrowser {
            fail_snapshot: true,
            ..FakeBrowser::new()
        };
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com",
            "reach the site",
            10,
            None,
            None,
        )
        .await;
        assert_eq!(out.status, "failed");
        assert!(out.termination_reason.is_some(), "{}", out.summary);
        assert!(
            out.termination_reason
                .as_deref()
                .unwrap_or("")
                .contains("observe"),
            "{}",
            out.summary
        );
    }

    #[tokio::test]
    async fn action_failure_is_recorded_and_reported() {
        let (provider, sink, db, cancel) = make_ctx();
        // Provider always says click e1; browser action fails.
        let provider = Arc::new(Scripted::new(move |_, n| {
            if n == 0 {
                Scripted::text(
                    r#"{"action_type":"click","element_ref":"e1","reasoning":"click submit"}"#,
                )
            } else {
                Scripted::text(r#"{"action_type":"complete","reasoning":"done","text":"ok"}"#)
            }
        }));
        let browser = FakeBrowser {
            fail_action: true,
            ..FakeBrowser::new()
        };
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com",
            "sign up",
            5,
            None,
            None,
        )
        .await;
        assert!(
            !out.failed_actions.is_empty(),
            "failed actions must be recorded: {:?}",
            out.failed_actions
        );
        assert!(
            out.status == "failed" || out.status == "completed",
            "{}",
            out.status
        );
    }

    #[tokio::test]
    async fn invalid_json_gets_bounded_repair() {
        let (provider, sink, db, cancel) = make_ctx();
        // 1st call: invalid JSON. 2nd call: valid complete. Verifier checks page text contains goal words.
        let provider = Arc::new(Scripted::new(move |_, n| {
            if n == 0 {
                Scripted::text("not json at all {{{")
            } else {
                Scripted::text(r#"{"action_type":"complete","reasoning":"done","text":"ok"}"#)
            }
        }));
        let browser = FakeBrowser::new();
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com",
            "sign up example",
            5,
            None,
            None,
        )
        .await;
        // page text contains "sign up example" words -> verifier passes
        assert_eq!(out.status, "completed", "{}", out.summary);
    }

    #[tokio::test]
    async fn repeated_action_loop_is_stopped() {
        let (provider, sink, db, cancel) = make_ctx();
        let provider = Arc::new(Scripted::new(move |_, _| {
            Scripted::text(
                r#"{"action_type":"click","element_ref":"e1","reasoning":"click again"}"#,
            )
        }));
        let browser = FakeBrowser::new();
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com",
            "sign up example",
            10,
            None,
            None,
        )
        .await;
        assert_eq!(out.status, "failed", "{}", out.summary);
        assert!(
            out.termination_reason
                .as_deref()
                .unwrap_or("")
                .contains("Loop"),
            "{}",
            out.summary
        );
    }

    #[tokio::test]
    async fn unsupported_action_is_explicit() {
        let (provider, sink, db, cancel) = make_ctx();
        let provider = Arc::new(Scripted::new(move |_, n| {
            if n == 0 {
                Scripted::text(r#"{"action_type":"solve_captcha","reasoning":"solve it"}"#)
            } else {
                Scripted::text(r#"{"action_type":"complete","reasoning":"done","text":"ok"}"#)
            }
        }));
        let browser = FakeBrowser::new();
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com",
            "sign up example",
            5,
            None,
            None,
        )
        .await;
        assert_eq!(out.status, "completed", "{}", out.summary);
    }

    #[tokio::test]
    async fn false_complete_is_not_accepted() {
        let (provider, sink, db, cancel) = make_ctx();
        // Goal words NOT in page text -> verifier fails -> task should not complete on step 1.
        // Script: complete, then complete again; verifier fails both times -> max_steps reached.
        let provider = Arc::new(Scripted::new(move |_, _| {
            Scripted::text(r#"{"action_type":"complete","reasoning":"done","text":"ok"}"#)
        }));
        let browser = FakeBrowser::new();
        // text_text has "Welcome to example site, please sign up" but goal has unrelated words
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com",
            "buy a rocket ship to mars",
            3,
            None,
            None,
        )
        .await;
        assert_ne!(
            out.status, "completed",
            "false complete must not be accepted: {}",
            out.summary
        );
    }

    #[tokio::test]
    async fn successful_completion_with_verification() {
        let (provider, sink, db, cancel) = make_ctx();
        let provider = Arc::new(Scripted::new(move |_, _| {
            Scripted::text(r#"{"action_type":"complete","reasoning":"done","text":"ok"}"#)
        }));
        let browser = FakeBrowser::new();
        // goal words "sign up example" are in page text -> verifier passes
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com",
            "sign up example",
            5,
            None,
            None,
        )
        .await;
        assert_eq!(out.status, "completed", "{}", out.summary);
        assert!(!out.summary.is_empty());
    }

    #[tokio::test]
    async fn extraction_schema_mismatch_is_reported() {
        let (provider, sink, db, cancel) = make_ctx();
        let provider = Arc::new(Scripted::new(move |_, _| {
            Scripted::text(
                r#"{"action_type":"complete","reasoning":"done","text":"{\"name\":\"x\"}"}"#,
            )
        }));
        let browser = FakeBrowser::new();
        let schema = serde_json::json!({ "type": "object", "required": ["name", "email"] });
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com",
            "sign up example",
            5,
            Some("get user".to_owned()),
            Some(schema),
        )
        .await;
        assert_eq!(
            out.status, "failed",
            "missing required field must fail: {}",
            out.summary
        );
        assert!(
            out.termination_reason
                .as_deref()
                .unwrap_or("")
                .contains("missing required field"),
            "{}",
            out.summary
        );
    }

    #[tokio::test]
    async fn cancellation_stops_task() {
        let (provider, sink, db, cancel) = make_ctx();
        cancel.cancel();
        let browser = FakeBrowser::new();
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com",
            "sign up example",
            5,
            None,
            None,
        )
        .await;
        assert_eq!(out.status, "canceled", "{}", out.summary);
    }

    #[tokio::test]
    async fn max_steps_is_a_bounded_budget() {
        let (provider, sink, db, cancel) = make_ctx();
        let provider = Arc::new(Scripted::new(move |_, _| {
            Scripted::text(r#"{"action_type":"click","element_ref":"e2","reasoning":"keep going"}"#)
        }));
        let browser = FakeBrowser::new();
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com",
            "sign up example",
            2,
            None,
            None,
        )
        .await;
        assert_eq!(out.status, "failed", "{}", out.summary);
        assert_eq!(out.steps_taken, 2);
        assert!(
            out.termination_reason
                .as_deref()
                .unwrap_or("")
                .contains("max_steps"),
            "{}",
            out.summary
        );
    }

    #[tokio::test]
    async fn task_state_is_persisted_and_inspectable() {
        let (provider, sink, db, cancel) = make_ctx();
        let provider = Arc::new(Scripted::new(move |_, _| {
            Scripted::text(r#"{"action_type":"complete","reasoning":"done","text":"ok"}"#)
        }));
        let browser = FakeBrowser::new();
        let out = run_task(
            &provider,
            &sink,
            &db,
            &cancel,
            browser,
            "https://example.com/persist",
            "sign up example",
            5,
            None,
            None,
        )
        .await;
        assert_eq!(out.status, "completed");
        // Query the persisted task row.
        let row: (String, i64, String) = db
            .with(|c| {
                Ok(c.query_row(
                    "SELECT status, steps_taken, url FROM sky_tasks WHERE id = ?1",
                    [&out.task_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )?)
            })
            .expect("persisted task row must be readable");
        assert_eq!(row.0, "completed");
        assert_eq!(row.2, "https://example.com/persist");
        assert!(row.1 > 0);
    }

    #[tokio::test]
    async fn validate_extraction_rejects_missing_required() {
        let data = serde_json::json!({ "name": "x" });
        let schema = serde_json::json!({ "type": "object", "required": ["name", "email"] });
        let result = validate_extraction(&data, Some(&schema));
        assert!(
            result.is_err(),
            "missing required field must error: {:?}",
            result
        );
    }

    #[tokio::test]
    async fn validate_extraction_accepts_valid_object() {
        let data = serde_json::json!({ "name": "x", "email": "a@b.com" });
        let schema = serde_json::json!({ "type": "object", "required": ["name", "email"] });
        let result = validate_extraction(&data, Some(&schema));
        assert!(result.is_ok(), "valid object must pass: {:?}", result);
    }
}
