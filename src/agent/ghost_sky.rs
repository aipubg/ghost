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

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::text::unix_ms;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
