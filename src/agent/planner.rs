//! MetaGPT-DNA: dependency-aware Plan/Task, CostManager, multi-role Team SOP.
//!
//! Extracted best-abilities from MetaGPT's ghost-metagpt workspace and merged
//! with Ghost's existing BM25+RRF memory and workflow execution engine.
//!
//! New abilities:
//!   Plan + Task with dependency DAG  — next_actionable_task() / mark_finished()
//!   CostManager                      — per-session budget tracking + hard stop
//!   Team SOP                         — ProductManager→Architect→Engineer→QA chain
//!   Knowledge store                  — structured key-value facts separate from episodic memory

use anyhow::{bail, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::db::Db;
use super::text::unix_ms;

// ── Plan / Task ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub task_id: String,
    /// IDs of tasks that must be finished before this one may start.
    pub dependent_task_ids: Vec<String>,
    pub instruction: String,
    /// Optional target file this task writes.
    pub target_file: String,
    pub is_finished: bool,
    pub code: Option<String>,
    pub result: Option<String>,
}

impl Task {
    pub fn new(task_id: impl Into<String>, instruction: impl Into<String>) -> Self {
        Self {
            task_id: task_id.into(),
            dependent_task_ids: Vec::new(),
            instruction: instruction.into(),
            target_file: String::new(),
            is_finished: false,
            code: None,
            result: None,
        }
    }

    pub fn with_deps(mut self, deps: Vec<String>) -> Self {
        self.dependent_task_ids = deps;
        self
    }

    pub fn with_target(mut self, file: impl Into<String>) -> Self {
        self.target_file = file.into();
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub id: String,
    pub goal: String,
    pub tasks: Vec<Task>,
    pub created_ms: i64,
}

impl Plan {
    pub fn new(goal: impl Into<String>) -> Self {
        Self {
            id: uuid(),
            goal: goal.into(),
            tasks: Vec::new(),
            created_ms: unix_ms(),
        }
    }

    pub fn add(&mut self, task: Task) {
        self.tasks.push(task);
    }

    /// Find the first task whose dependencies are all finished, that isn't
    /// itself finished yet. This mirrors MetaGPT's `next_actionable_task_mut`.
    pub fn next_actionable(&self) -> Option<&Task> {
        let finished: std::collections::HashSet<&str> = self
            .tasks
            .iter()
            .filter(|t| t.is_finished)
            .map(|t| t.task_id.as_str())
            .collect();
        self.tasks.iter().find(|t| {
            !t.is_finished
                && t.dependent_task_ids
                    .iter()
                    .all(|d| finished.contains(d.as_str()))
        })
    }

    pub fn mark_finished(&mut self, task_id: &str, code: Option<String>, result: Option<String>) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.task_id == task_id) {
            t.is_finished = true;
            t.code = code;
            t.result = result;
        }
    }

    pub fn is_done(&self) -> bool {
        self.tasks.iter().all(|t| t.is_finished)
    }

    pub fn done_count(&self) -> usize {
        self.tasks.iter().filter(|t| t.is_finished).count()
    }

    pub fn summary(&self) -> String {
        format!(
            "Plan '{}' — {}/{} tasks done",
            self.goal,
            self.done_count(),
            self.tasks.len()
        )
    }
}

fn uuid() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    format!("plan-{:x}-{:x}", unix_ms(), nanos)
}

// ── Plan DB persistence ───────────────────────────────────────────────────────

pub fn plan_save(db: &Db, plan: &Plan) -> Result<()> {
    let data = serde_json::to_string(plan)?;
    db.with(|c| {
        c.execute(
            "INSERT OR REPLACE INTO plans (id, goal, data, ts) VALUES (?1, ?2, ?3, ?4)",
            params![plan.id, plan.goal, data, unix_ms()],
        )?;
        Ok(())
    })
}

pub fn plan_load(db: &Db, id: &str) -> Result<Option<Plan>> {
    db.with(|c| {
        let res: Option<String> = c
            .query_row("SELECT data FROM plans WHERE id = ?1", [id], |r| r.get(0))
            .ok();
        Ok(res.and_then(|s| serde_json::from_str(&s).ok()))
    })
}

pub fn plan_list(db: &Db) -> Result<Vec<(String, String, bool)>> {
    db.with(|c| {
        let mut st = c.prepare("SELECT id, goal, data FROM plans ORDER BY ts DESC LIMIT 20")?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows.flatten() {
            let done = serde_json::from_str::<Plan>(&row.2)
                .map(|p| p.is_done())
                .unwrap_or(false);
            out.push((row.0, row.1, done));
        }
        Ok(out)
    })
}

pub fn plan_delete(db: &Db, id: &str) -> Result<usize> {
    db.with(|c| Ok(c.execute("DELETE FROM plans WHERE id = ?1", [id])?))
}

// ── CostManager ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct CostManager {
    pub total_cost: f64,
    pub max_budget: f64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

impl CostManager {
    pub fn new(max_budget: f64) -> Self {
        Self {
            max_budget,
            ..Default::default()
        }
    }

    /// Add costs from one LLM call. Pricing: input $3/MTok, output $15/MTok (Sonnet 4.5 rates).
    pub fn record(&mut self, input_tokens: u64, output_tokens: u64) {
        self.prompt_tokens += input_tokens;
        self.completion_tokens += output_tokens;
        let cost = (input_tokens as f64 * 3.0 + output_tokens as f64 * 15.0) / 1_000_000.0;
        self.total_cost += cost;
    }

    /// Return Err if budget is exhausted.
    pub fn check_balance(&self) -> Result<()> {
        if self.max_budget > 0.0 && self.total_cost >= self.max_budget {
            bail!(
                "budget exhausted: ${:.4} used of ${:.4} limit",
                self.total_cost,
                self.max_budget
            );
        }
        Ok(())
    }

    pub fn report(&self) -> String {
        format!(
            "tokens: {}↑ {}↓ | cost: ${:.4} / budget ${:.4}",
            self.prompt_tokens, self.completion_tokens, self.total_cost, self.max_budget
        )
    }
}

// ── Knowledge store ───────────────────────────────────────────────────────────
// Structured key-value facts, separate from FTS5 episodic memory.
// Mirrors MetaGPT LongTermMemory.knowledge_store.

pub fn know_save(db: &Db, key: &str, value: &str) -> Result<()> {
    let value = super::shield::redact(value);
    let key = key.trim().to_lowercase();
    if key.is_empty() {
        bail!("key must not be empty");
    }
    db.with(|c| {
        c.execute(
            "INSERT OR REPLACE INTO knowledge (key, value, ts) VALUES (?1, ?2, ?3)",
            params![key, value, unix_ms()],
        )?;
        Ok(())
    })
}

pub fn know_get(db: &Db, key: &str) -> Result<Option<String>> {
    let key = key.trim().to_lowercase();
    db.with(|c| {
        Ok(
            c.query_row("SELECT value FROM knowledge WHERE key = ?1", [&key], |r| {
                r.get(0)
            })
            .ok(),
        )
    })
}

pub fn know_delete(db: &Db, key: &str) -> Result<bool> {
    let key = key.trim().to_lowercase();
    db.with(|c| Ok(c.execute("DELETE FROM knowledge WHERE key = ?1", [&key])? > 0))
}

/// Search knowledge store: returns all entries whose key or value contains
/// `query` (case-insensitive substring). Like MetaGPT's `search_knowledge`.
pub fn know_search(db: &Db, query: &str) -> Result<Vec<(String, String)>> {
    let q = format!("%{}%", query.to_lowercase());
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT key, value FROM knowledge WHERE lower(key) LIKE ?1 OR lower(value) LIKE ?1 ORDER BY ts DESC LIMIT 20"
        )?;
        let rows = st.query_map([&q], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.flatten().collect())
    })
}

pub fn know_list(db: &Db) -> Result<Vec<(String, String)>> {
    db.with(|c| {
        let mut st = c.prepare("SELECT key, value FROM knowledge ORDER BY ts DESC LIMIT 50")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.flatten().collect())
    })
}

// ── Team SOP pipeline ─────────────────────────────────────────────────────────
//
// Mirrors MetaGPT's Team.hire_standard_team() + run() logic but executed as
// a single synchronous pass: each Role calls the LLM once and passes its
// ActionOutput to the next Role, like a waterfall SOP.
//
// Roles: UserProxy → ProductManager → Architect → Engineer → QaEngineer
// Each role gets a system prompt defining its expertise and goal.

#[derive(Debug, Clone)]
pub struct RoleProfile {
    pub name: &'static str,
    pub profile: &'static str,
    pub goal: &'static str,
    pub constraints: &'static str,
}

impl RoleProfile {
    pub fn system_prompt(&self) -> String {
        format!(
            "You are a {profile}, named {name}. Your goal is: {goal}. \
Constraints: {constraints}. \
Reply concisely with structured output only. \
Do not ask clarifying questions.",
            profile = self.profile,
            name = self.name,
            goal = self.goal,
            constraints = self.constraints,
        )
    }
}

pub const ROLE_PRODUCT_MANAGER: RoleProfile = RoleProfile {
    name: "Alex",
    profile: "Product Manager",
    goal: "Analyze the requirement and write a clear, numbered Product Requirements Document (PRD) with features, user stories, and acceptance criteria",
    constraints: "Output only the PRD. No preamble.",
};

pub const ROLE_ARCHITECT: RoleProfile = RoleProfile {
    name: "Bob",
    profile: "Software Architect",
    goal: "Design the system architecture: list components, data flows, APIs, and technology choices based on the PRD",
    constraints: "Output only the System Design document. Use clear section headers.",
};

pub const ROLE_PROJECT_MANAGER: RoleProfile = RoleProfile {
    name: "Eve",
    profile: "Project Manager",
    goal: "Break the System Design into a numbered task list with file targets and dependency IDs (depends_on: [task_id, ...])",
    constraints: "Output only the task list as: ID. [deps] description → target_file",
};

pub const ROLE_ENGINEER: RoleProfile = RoleProfile {
    name: "Alex",
    profile: "Software Engineer",
    goal: "Implement the code for each task in the task list. Output complete, working code files",
    constraints: "Output only code blocks labeled with their filename. No explanation.",
};

pub const ROLE_QA_ENGINEER: RoleProfile = RoleProfile {
    name: "David",
    profile: "QA Engineer",
    goal: "Write a test plan and test code that validates all features from the PRD and verifies the implementation",
    constraints: "Output only test code and a brief test plan. Use the same language as the implementation.",
};

/// Run the full multi-role SOP pipeline and return each role's output.
/// Callers supply an async LLM call closure; this keeps planner.rs sync-compatible.
pub fn sop_pipeline_prompts(requirement: &str) -> Vec<(&'static str, String, String)> {
    // Returns (role_name, system_prompt, user_message) tuples — the caller fires each one.
    vec![
        (
            "ProductManager",
            ROLE_PRODUCT_MANAGER.system_prompt(),
            format!("## User Requirement\n{requirement}"),
        ),
        (
            "Architect",
            ROLE_ARCHITECT.system_prompt(),
            String::new(), // filled by caller with PM output
        ),
        (
            "ProjectManager",
            ROLE_PROJECT_MANAGER.system_prompt(),
            String::new(), // filled by caller with Architect output
        ),
        (
            "Engineer",
            ROLE_ENGINEER.system_prompt(),
            String::new(), // filled by caller with PM output
        ),
        (
            "QaEngineer",
            ROLE_QA_ENGINEER.system_prompt(),
            String::new(), // filled by caller with Engineer output
        ),
    ]
}
