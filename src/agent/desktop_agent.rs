//! Desktop observe / act / verify / recover loop.
//!
//! Built on Ghost's existing UIA layer (`hands`, UIA-first) with screenshots /
//! coordinates as the visual fallback for surfaces that expose no usable UIA
//! tree. Every material action is followed by a fresh observation so the
//! resulting app state is verified rather than assumed.

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

// ── Observation (desktop state) ─────────────────────────────────────────────

/// One observation of a window's UIA state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Observation {
    pub window: String,
    pub process: Option<String>,
    pub title: String,
    pub controls: Vec<Control>,
    pub focused: Option<String>,
    pub visible_text: String,
}

/// A control read from the UIA tree (or visual fallback).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Control {
    pub id: usize,
    pub role: String,
    pub name: String,
    pub automation_id: Option<String>,
    pub bounds: Option<[i32; 4]>,
    pub value: Option<String>,
    pub focused: bool,
}

// ── Actions ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Click {
        id: usize,
    },
    DoubleClick {
        id: usize,
    },
    RightClick {
        id: usize,
    },
    Fill {
        id: usize,
        text: String,
    },
    Focus {
        id: usize,
    },
    Type {
        text: String,
    },
    Key {
        keys: String,
    },
    Scroll {
        direction: String,
        amount: i64,
        id: Option<usize>,
    },
    Drag {
        id: usize,
        to_id: usize,
    },
    Wait {
        seconds: f64,
    },
}

impl Action {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Click { .. } => "click",
            Self::DoubleClick { .. } => "double_click",
            Self::RightClick { .. } => "right_click",
            Self::Fill { .. } => "fill",
            Self::Focus { .. } => "focus",
            Self::Type { .. } => "type",
            Self::Key { .. } => "key",
            Self::Scroll { .. } => "scroll",
            Self::Drag { .. } => "drag",
            Self::Wait { .. } => "wait",
        }
    }
}

// ── Per-step result ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Succeeded,
    Failed,
    Unknown,
    NeedsUser,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepResult {
    pub status: StepStatus,
    pub action: String,
    pub summary: String,
    pub evidence: String,
    pub next_action: Option<String>,
}

// ── Driver abstraction ──────────────────────────────────────────────────────

/// Hands the desktop to the loop. Implemented by `hands::run` in production
/// and by fakes in tests.
#[async_trait]
pub trait DesktopDriver: Send + Sync {
    async fn observe(&self, window: &str) -> Result<Observation>;
    async fn act(&self, action: &Action) -> Result<StepResult>;
}

// ── Plan / goal ─────────────────────────────────────────────────────────────

/// One planned step: the action plus the state transition it is expected to
/// cause, expressed as text the verifier can match against the next observation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedStep {
    pub action: Action,
    /// Human description of the expected change (e.g. "the Save dialog opens").
    pub expect: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopGoal {
    pub window: String,
    pub goal: String,
    pub steps: Vec<PlannedStep>,
    pub max_steps: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopRunOutput {
    pub window: String,
    pub status: String,
    pub steps_taken: u32,
    pub step_results: Vec<StepResult>,
    pub last_observation: Option<Observation>,
    pub summary: String,
}

// ── Agent loop ──────────────────────────────────────────────────────────────

/// Run a desktop goal as an observe -> act -> verify -> recover loop.
/// Each material action is re-observed afterwards; if the expected transition
/// did not happen, the step is marked failed with a next_action hint instead
/// of pretending success.
pub async fn run_desktop_goal(
    driver: &dyn DesktopDriver,
    goal: DesktopGoal,
) -> Result<DesktopRunOutput> {
    let mut step_results: Vec<StepResult> = Vec::new();
    let mut last_observation: Option<Observation> = Some(driver.observe(&goal.window).await?);
    let mut steps_taken: u32 = 0;
    let mut status = "running".to_owned();

    for (i, step) in goal.steps.iter().enumerate() {
        if steps_taken >= goal.max_steps {
            status = "failed".to_owned();
            break;
        }
        steps_taken = i as u32 + 1;

        let before = last_observation.clone();

        // Act.
        let result = driver.act(&step.action).await;
        let step_result = match result {
            Ok(mut r) => {
                // Verify: re-observe after material actions.
                let material = matches!(
                    step.action,
                    Action::Click { .. }
                        | Action::DoubleClick { .. }
                        | Action::RightClick { .. }
                        | Action::Fill { .. }
                        | Action::Type { .. }
                        | Action::Key { .. }
                        | Action::Drag { .. }
                        | Action::Wait { .. }
                );
                if material {
                    match driver.observe(&goal.window).await {
                        Ok(after) => {
                            last_observation = Some(after.clone());
                            if transition_happened(&before, &after, &step.expect) {
                                if r.status == StepStatus::Unknown {
                                    r.status = StepStatus::Succeeded;
                                }
                                r.summary = format!("{}. {}", r.summary, step.expect);
                            } else {
                                r.status = StepStatus::Failed;
                                r.next_action = Some(format!(
                                    "re-observe and retry the step or choose a different control; expected: {}",
                                    step.expect
                                ));
                                r.summary =
                                    format!("expected transition not verified: {}", step.expect);
                            }
                            r.evidence = format!(
                                "{}\npost-action observation: {}",
                                r.evidence, after.visible_text
                            );
                        }
                        Err(e) => {
                            r.status = StepStatus::Failed;
                            r.next_action = Some(format!("window observation failed: {e}"));
                            r.summary = format!("could not re-observe window after action: {e}");
                        }
                    }
                }
                r
            }
            Err(e) => StepResult {
                status: StepStatus::Failed,
                action: step.action.label().to_owned(),
                summary: format!("action failed: {e}"),
                evidence: e.to_string(),
                next_action: Some(
                    "re-observe the window and retry with a fresh control reference".to_owned(),
                ),
            },
        };

        step_results.push(step_result.clone());
        let failed = matches!(
            step_result.status,
            StepStatus::Failed | StepStatus::NeedsUser
        );

        // Recover: on failure, take a fresh observation so the next plan uses
        // current control references (numbers go stale after tree changes).
        if failed {
            if let Ok(obs) = driver.observe(&goal.window).await {
                last_observation = Some(obs);
            }
            status = "failed".to_owned();
            break;
        }

        if i == goal.steps.len() - 1 {
            status = "completed".to_owned();
        }
    }

    if status == "running" {
        status = "completed".to_owned();
    }

    let summary = if status == "completed" {
        format!("Desktop goal completed after {} steps.", steps_taken)
    } else {
        format!(
            "Desktop goal stopped after {} steps: {}",
            steps_taken, status
        )
    };

    Ok(DesktopRunOutput {
        window: goal.window,
        status,
        steps_taken,
        step_results,
        last_observation,
        summary,
    })
}

/// Heuristic: did the observation change in a way consistent with expect?
///
/// A blank expectation is NOT automatic success — the before/after observations
/// must differ for us to believe anything happened. When an expectation is
/// given, we match its keywords against the *new* visible text *and* require
/// the observation to have changed from before the action.
fn transition_happened(before: &Option<Observation>, after: &Observation, expect: &str) -> bool {
    let expect = expect.trim();

    // Check whether something actually changed between before and after.
    let changed = match before {
        Some(b) => b.visible_text != after.visible_text || b.title != after.title,
        None => true, // no before → first observation, treat as changed
    };

    if expect.is_empty() {
        // No expectation given: require *some* observable change.
        return changed;
    }

    let e = expect.to_ascii_lowercase();
    let words: Vec<&str> = e.split_whitespace().collect();
    if words.is_empty() {
        return changed;
    }
    let hay = format!("{} {}", after.visible_text, after.title);
    let hay = hay.to_ascii_lowercase();

    // Check the expectation keywords appear in the *new* observation
    // but NOT already in the *before* observation (prevents stale text match).
    let before_hay = before
        .as_ref()
        .map(|b| format!("{} {}", b.visible_text, b.title).to_ascii_lowercase())
        .unwrap_or_default();

    let newly_matched = words
        .iter()
        .filter(|w| hay.contains(**w) && !before_hay.contains(**w))
        .count();
    let still_matched = words.iter().filter(|w| hay.contains(**w)).count();

    // If new keywords appeared that weren't in before, that's strong evidence.
    // Otherwise fall back to requiring at least 50% keyword match AND a change.
    if newly_matched > 0 {
        (newly_matched + still_matched) * 2 >= words.len() * 2
    } else {
        changed && still_matched * 2 >= words.len()
    }
}

// ── Production driver over hands (UIA-first) ────────────────────────────────

#[async_trait]
impl DesktopDriver for HandsDriver {
    async fn observe(&self, window: &str) -> Result<Observation> {
        let obs = read_window(window)?;
        // If UIA returned very little information, attempt a screenshot fallback
        // so the caller at least gets visible_text from OCR / screen content.
        if obs.controls.is_empty() && obs.visible_text.trim().is_empty() {
            if let Ok(look) = crate::agent::sight::look(None, 0) {
                return Ok(Observation {
                    window: window.to_owned(),
                    process: obs.process,
                    title: obs.title,
                    controls: vec![],
                    focused: None,
                    visible_text: look.text,
                });
            }
        }
        Ok(obs)
    }
    async fn act(&self, action: &Action) -> Result<StepResult> {
        let input = action_to_value(action);
        let out = super_hands_run(&input)?;
        // Detect failure indicators in hands output — an Ok(String) from hands
        // that describes a failure should not be reported as Succeeded.
        let lower = out.to_ascii_lowercase();
        let failed = lower.contains("error:") || lower.contains("failed:")
            || lower.contains("not found") || lower.contains("no such")
            || lower.contains("cannot find") || lower.contains("timed out");
        let status = if failed {
            StepStatus::Failed
        } else {
            StepStatus::Succeeded
        };
        Ok(StepResult {
            status,
            action: action.label().to_owned(),
            summary: out.clone(),
            evidence: out,
            next_action: if failed {
                Some("re-observe and try a different approach".to_owned())
            } else {
                None
            },
        })
    }
}

pub struct HandsDriver;

impl HandsDriver {
    pub fn new() -> Self {
        Self
    }
}

fn action_to_value(action: &Action) -> Value {
    match action {
        Action::Click { id } => json!({ "action": "act", "steps": [{ "do": "click", "id": id }] }),
        Action::DoubleClick { id } => {
            json!({ "action": "act", "steps": [{ "do": "double_click", "id": id }] })
        }
        Action::RightClick { id } => {
            json!({ "action": "act", "steps": [{ "do": "right_click", "id": id }] })
        }
        Action::Fill { id, text } => {
            json!({ "action": "act", "steps": [{ "do": "fill", "id": id, "text": text }] })
        }
        Action::Focus { id } => json!({ "action": "act", "steps": [{ "do": "focus", "id": id }] }),
        Action::Type { text } => {
            json!({ "action": "act", "steps": [{ "do": "type", "text": text }] })
        }
        Action::Key { keys } => {
            json!({ "action": "act", "steps": [{ "do": "key", "keys": keys }] })
        }
        Action::Scroll {
            direction,
            amount,
            id,
        } => {
            json!({ "action": "act", "steps": [{ "do": "scroll", "direction": direction, "amount": amount, "id": id }] })
        }
        Action::Drag { id, to_id } => {
            json!({ "action": "act", "steps": [{ "do": "drag", "id": id, "to_id": to_id }] })
        }
        Action::Wait { seconds } => {
            json!({ "action": "act", "steps": [{ "do": "wait", "seconds": seconds }] })
        }
    }
}

/// Read a window's UIA state into an Observation via hands `action=read`.
fn read_window(window: &str) -> Result<Observation> {
    let input = json!({ "action": "read", "window": window });
    let out = super_hands_run(&input)?;
    // hands read returns a human-readable control list; parse a best-effort tree.
    Ok(observation_from_read(window, &out))
}

fn observation_from_read(window: &str, out: &str) -> Observation {
    let mut controls = Vec::new();
    let mut visible_text = String::new();
    for (i, line) in out.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        visible_text.push_str(line);
        visible_text.push('\n');
        // Each numbered line is treated as one control.
        controls.push(Control {
            id: i + 1,
            role: control_role(line),
            name: control_name(line),
            automation_id: None,
            bounds: None,
            value: None,
            focused: false,
        });
    }
    Observation {
        window: window.to_owned(),
        process: None,
        title: window.to_owned(),
        controls,
        focused: None,
        visible_text: visible_text.trim().to_owned(),
    }
}

fn control_role(line: &str) -> String {
    let l = line.to_ascii_lowercase();
    if l.contains("button") {
        "button".to_owned()
    } else if l.contains("edit") || l.contains("text") {
        "edit".to_owned()
    } else if l.contains("combo") || l.contains("select") {
        "combo".to_owned()
    } else {
        "control".to_owned()
    }
}

fn control_name(line: &str) -> String {
    // Take everything after the first ". " or ")" as the name.
    let rest = line
        .split_once(". ")
        .map(|(_, r)| r)
        .unwrap_or(line)
        .split_once(") ")
        .map(|(_, r)| r)
        .unwrap_or(line);
    rest.trim().to_owned()
}

// These resolve to the real hands functions via the tools crate re-exports.
fn super_hands_run(input: &Value) -> Result<String> {
    // hands::run is a blocking UIA call; run it on a blocking thread.
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::agent::hands::run(input)
    }))
    .map_err(|_| anyhow::anyhow!("hands::run panicked"))??;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeDriver {
        observations: Mutex<Vec<Observation>>,
        actions: Mutex<Vec<String>>,
        fail_act: bool,
        fail_observe: bool,
    }

    impl FakeDriver {
        fn new() -> Self {
            Self {
                observations: Mutex::new(vec![]),
                actions: Mutex::new(vec![]),
                fail_act: false,
                fail_observe: false,
            }
        }
        fn with_observation(self, obs: Observation) -> Self {
            self.observations.lock().unwrap().push(obs);
            self
        }
        fn fail_act(mut self, v: bool) -> Self {
            self.fail_act = v;
            self
        }
    }

    #[async_trait]
    impl DesktopDriver for FakeDriver {
        async fn observe(&self, _window: &str) -> Result<Observation> {
            if self.fail_observe {
                return Err(anyhow::anyhow!("observation failed"));
            }
            let mut obs = self.observations.lock().unwrap();
            if obs.is_empty() {
                return Ok(obs_default());
            }
            Ok(obs.remove(0))
        }
        async fn act(&self, action: &Action) -> Result<StepResult> {
            self.actions.lock().unwrap().push(format!("{:?}", action));
            if self.fail_act {
                return Err(anyhow::anyhow!("act failed"));
            }
            Ok(StepResult {
                status: StepStatus::Succeeded,
                action: action.label().to_owned(),
                summary: "done".to_owned(),
                evidence: "done".to_owned(),
                next_action: None,
            })
        }
    }

    fn obs(text: &str) -> Observation {
        Observation {
            window: "notepad".to_owned(),
            process: None,
            title: "notepad".to_owned(),
            controls: vec![],
            focused: None,
            visible_text: text.to_owned(),
        }
    }

    #[tokio::test]
    async fn verify_after_material_action() {
        let driver = FakeDriver::new()
            .with_observation(obs("Untitled - Notepad"))
            .with_observation(ops("text typed"));
        let goal = DesktopGoal {
            window: "notepad".to_owned(),
            goal: "type text".to_owned(),
            steps: vec![PlannedStep {
                action: Action::Type {
                    text: "hi".to_owned(),
                },
                expect: "text typed".to_owned(),
            }],
            max_steps: 5,
        };
        let out = run_desktop_goal(&driver, goal).await.unwrap();
        assert_eq!(out.status, "completed");
        assert_eq!(out.steps_taken, 1);
        assert!(out.step_results[0].status == StepStatus::Succeeded);
    }

    fn ops(text: &str) -> Observation {
        Observation {
            window: "notepad".to_owned(),
            process: None,
            title: "notepad".to_owned(),
            controls: vec![],
            focused: None,
            visible_text: text.to_owned(),
        }
    }

    fn obs_default() -> Observation {
        obs("notepad")
    }

    #[tokio::test]
    async fn failed_action_is_reported_and_stops() {
        let driver = FakeDriver::new()
            .with_observation(obs("notepad"))
            .fail_act(true);
        let goal = DesktopGoal {
            window: "notepad".to_owned(),
            goal: "x".to_owned(),
            steps: vec![PlannedStep {
                action: Action::Click { id: 1 },
                expect: "opened".to_owned(),
            }],
            max_steps: 5,
        };
        let out = run_desktop_goal(&driver, goal).await.unwrap();
        assert_eq!(out.status, "failed");
        assert_eq!(out.step_results[0].status, StepStatus::Failed);
        assert!(out.step_results[0].next_action.is_some());
    }

    #[tokio::test]
    async fn unverified_transition_fails() {
        // After acting, the re-observation does NOT match the expectation.
        let driver = FakeDriver::new()
            .with_observation(obs("notepad"))
            .with_observation(ops("unchanged"));
        let goal = DesktopGoal {
            window: "notepad".to_owned(),
            goal: "x".to_owned(),
            steps: vec![PlannedStep {
                action: Action::Click { id: 1 },
                expect: "saved".to_owned(),
            }],
            max_steps: 5,
        };
        let out = run_desktop_goal(&driver, goal).await.unwrap();
        assert_eq!(out.status, "failed");
        assert_eq!(out.step_results[0].status, StepStatus::Failed);
    }

    #[tokio::test]
    async fn recovery_takes_fresh_observation_after_failure() {
        let driver = FakeDriver::new()
            .with_observation(obs("notepad"))
            .fail_act(true);
        let goal = DesktopGoal {
            window: "notepad".to_owned(),
            goal: "x".to_owned(),
            steps: vec![
                PlannedStep {
                    action: Action::Click { id: 1 },
                    expect: "x".to_owned(),
                },
                PlannedStep {
                    action: Action::Click { id: 2 },
                    expect: "y".to_owned(),
                },
            ],
            max_steps: 10,
        };
        let out = run_desktop_goal(&driver, goal).await.unwrap();
        assert_eq!(out.status, "failed");
        assert_eq!(out.steps_taken, 1); // stopped after first failure
    }

    #[tokio::test]
    async fn blank_expect_requires_observable_change() {
        // Before and after are identical → blank expect should NOT pass.
        let driver = FakeDriver::new()
            .with_observation(obs("notepad"))
            .with_observation(obs("notepad")); // same text
        let goal = DesktopGoal {
            window: "notepad".to_owned(),
            goal: "do something".to_owned(),
            steps: vec![PlannedStep {
                action: Action::Click { id: 1 },
                expect: "".to_owned(), // blank
            }],
            max_steps: 5,
        };
        let out = run_desktop_goal(&driver, goal).await.unwrap();
        assert_eq!(out.status, "failed", "blank expect with no change must fail");
    }

    #[tokio::test]
    async fn stale_text_does_not_pass_keyword_verification() {
        // The word "saved" is already in the before observation.
        let driver = FakeDriver::new()
            .with_observation(obs("file saved indicator"))
            .with_observation(obs("file saved indicator")); // unchanged
        let goal = DesktopGoal {
            window: "notepad".to_owned(),
            goal: "save file".to_owned(),
            steps: vec![PlannedStep {
                action: Action::Key {
                    keys: "ctrl+s".to_owned(),
                },
                expect: "saved".to_owned(),
            }],
            max_steps: 5,
        };
        let out = run_desktop_goal(&driver, goal).await.unwrap();
        // "saved" was already there before the action — not newly appeared.
        assert_eq!(out.status, "failed", "stale text that was already present must not verify");
    }

    #[tokio::test]
    async fn empty_action_plan_reports_completed_zero_steps() {
        let driver = FakeDriver::new().with_observation(obs("notepad"));
        let goal = DesktopGoal {
            window: "notepad".to_owned(),
            goal: "nothing to do".to_owned(),
            steps: vec![],
            max_steps: 5,
        };
        let out = run_desktop_goal(&driver, goal).await.unwrap();
        assert_eq!(out.steps_taken, 0);
        assert_eq!(out.status, "completed");
    }

    #[tokio::test]
    async fn invalid_action_propagates_error() {
        // Using unsupported action string is caught at tools.rs level (bail!),
        // but test that an action that errors at driver level is properly failed.
        let driver = FakeDriver::new()
            .with_observation(obs("notepad"))
            .fail_act(true);
        let goal = DesktopGoal {
            window: "notepad".to_owned(),
            goal: "click".to_owned(),
            steps: vec![PlannedStep {
                action: Action::Click { id: 99999 },
                expect: "clicked".to_owned(),
            }],
            max_steps: 5,
        };
        let out = run_desktop_goal(&driver, goal).await.unwrap();
        assert_eq!(out.status, "failed");
        assert!(out.step_results[0].evidence.contains("act failed"));
    }

    #[tokio::test]
    async fn multi_step_success_requires_all_verified() {
        let driver = FakeDriver::new()
            .with_observation(obs("start"))
            .with_observation(obs("step one done"))
            .with_observation(obs("step two done"));
        let goal = DesktopGoal {
            window: "notepad".to_owned(),
            goal: "two steps".to_owned(),
            steps: vec![
                PlannedStep {
                    action: Action::Click { id: 1 },
                    expect: "step one done".to_owned(),
                },
                PlannedStep {
                    action: Action::Click { id: 2 },
                    expect: "step two done".to_owned(),
                },
            ],
            max_steps: 10,
        };
        let out = run_desktop_goal(&driver, goal).await.unwrap();
        assert_eq!(out.status, "completed");
        assert_eq!(out.steps_taken, 2);
        assert!(out.step_results.iter().all(|r| r.status == StepStatus::Succeeded));
    }

    #[test]
    fn transition_happened_blank_expect_no_change() {
        let before = obs("same text");
        let after = obs("same text");
        assert!(!transition_happened(&Some(before), &after, ""));
    }

    #[test]
    fn transition_happened_blank_expect_with_change() {
        let before = obs("old text");
        let after = obs("new text");
        assert!(transition_happened(&Some(before), &after, ""));
    }

    #[test]
    fn transition_happened_stale_keyword_no_change() {
        let before = obs("file saved");
        let after = obs("file saved");
        assert!(!transition_happened(&Some(before), &after, "saved"));
    }

    #[test]
    fn transition_happened_new_keyword_appears() {
        let before = obs("untitled");
        let after = obs("document saved");
        assert!(transition_happened(&Some(before), &after, "saved"));
    }
}
