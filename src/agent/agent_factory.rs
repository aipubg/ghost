//! Dynamic Agent Factory & lifecycle controller.
//!
//! Spawns, reuses, tracks performance of, replaces (on underperformance/failure),
//! and terminates specialized worker, verification, and manager agents with
//! explicit objectives, completion conditions, isolated workspaces, and models.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::coordination::Job;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentLifecycleState {
    Spawning,
    Active,
    WaitingResource,
    Completed,
    Underperforming,
    Replaced,
    Terminated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentMetrics {
    pub attempts: u32,
    pub verified_passes: u32,
    pub rejections: u32,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub total_latency_ms: u64,
    pub reuse_count: u32,
}

impl Default for AgentMetrics {
    fn default() -> Self {
        Self {
            attempts: 0,
            verified_passes: 0,
            rejections: 0,
            tokens_in: 0,
            tokens_out: 0,
            total_latency_ms: 0,
            reuse_count: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedAgent {
    pub agent_id: String,
    pub job_id: String,
    pub manager_id: Option<String>,
    pub role: String,
    pub objective: String,
    pub expected_output: String,
    pub completion_criteria: Vec<String>,
    pub capability: String,
    pub tools_access: String,
    pub assigned_model: String,
    pub workspace: PathBuf,
    pub state: AgentLifecycleState,
    pub metrics: AgentMetrics,
    pub last_error: String,
}

#[derive(Debug, Clone)]
pub struct SpawnDecision {
    pub agent_id: String,
    pub workspace: PathBuf,
    #[cfg_attr(not(test), allow(dead_code))]
    pub reused: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub replaced_previous: Option<String>,
}

#[derive(Debug, Default)]
pub struct AgentFactory {
    run_id: String,
    agents: HashMap<String, ManagedAgent>,
    active_ids: HashSet<String>,
    seq: u32,
    /// Per job_id -> models that failed or were rejected on prior attempts.
    job_avoid_models: HashMap<String, Vec<String>>,
    /// Per job_id -> most recent agent_id (so underperforming agents get replaced cleanly).
    last_for_job: HashMap<String, String>,
}

impl AgentFactory {
    pub fn new(run_id: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
            ..Default::default()
        }
    }

    pub fn avoid_models_for(&self, job_id: &str) -> Vec<String> {
        self.job_avoid_models
            .get(job_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Spawn a new specialized agent or reuse an idle verified compatible worker
    /// for sequential follow-up work when beneficial and not excluded.
    pub fn allocate_worker(
        &mut self,
        root_dir: &Path,
        job: &Job,
        allow_reuse: bool,
    ) -> SpawnDecision {
        let had_failure = self.last_for_job.contains_key(&job.id)
            && self
                .last_for_job
                .get(&job.id)
                .and_then(|id| self.agents.get(id))
                .is_some_and(|a| {
                    matches!(
                        a.state,
                        AgentLifecycleState::Underperforming | AgentLifecycleState::Replaced
                    )
                });

        // Reuse a previously verified, currently idle agent with identical role/capability/tools
        // if sequential reuse is explicitly safe and allowed.
        if allow_reuse && !had_failure {
            let candidate_id = self
                .agents
                .values()
                .find(|a| {
                    !self.active_ids.contains(&a.agent_id)
                        && a.state == AgentLifecycleState::Completed
                        && a.metrics.rejections == 0
                        && a.role == job.role
                        && a.capability == job.capability
                        && a.tools_access == job.tools
                        && a.manager_id == job.manager
                })
                .map(|a| a.agent_id.clone());

            if let Some(id) = candidate_id {
                let ws = self.agents[&id].workspace.clone();
                if let Some(a) = self.agents.get_mut(&id) {
                    a.state = AgentLifecycleState::Active;
                    a.job_id = job.id.clone();
                    a.objective = job.task.clone();
                    a.expected_output = job.expected_output.clone();
                    a.completion_criteria = job.completion_criteria.clone();
                    a.metrics.reuse_count += 1;
                }
                self.active_ids.insert(id.clone());
                self.last_for_job.insert(job.id.clone(), id.clone());
                return SpawnDecision {
                    agent_id: id,
                    workspace: ws,
                    reused: true,
                    replaced_previous: None,
                };
            }
        }

        let replaced_previous = if had_failure {
            let prev = self.last_for_job.get(&job.id).cloned();
            if let Some(pid) = &prev {
                if let Some(pa) = self.agents.get_mut(pid) {
                    pa.state = AgentLifecycleState::Replaced;
                }
                self.active_ids.remove(pid);
            }
            prev
        } else {
            None
        };

        self.seq += 1;
        let suffix = if self.seq == 1 && !had_failure {
            job.id.clone()
        } else {
            format!("{}_a{}", job.id, self.seq)
        };
        // Keep semantic job IDs first so memory::normalize_agent_id's 48-char limit
        // preserves role/locality markers while still isolating runs and workspaces.
        let run_tag = self.run_id.strip_prefix("orch_").unwrap_or(&self.run_id);
        let run_short: String = run_tag.chars().take(12).collect();
        let agent_id = format!("{suffix}_{run_short}");
        let workspace = super::profiles::workspace(root_dir, &agent_id);
        let expected_output = if job.expected_output.trim().is_empty() {
            format!(
                "Verified completion of: {}",
                super::text::preview(&job.task, 160)
            )
        } else {
            job.expected_output.clone()
        };

        self.agents.insert(
            agent_id.clone(),
            ManagedAgent {
                agent_id: agent_id.clone(),
                job_id: job.id.clone(),
                manager_id: job.manager.clone(),
                role: job.role.clone(),
                objective: job.task.clone(),
                expected_output,
                completion_criteria: job.completion_criteria.clone(),
                capability: job.capability.clone(),
                tools_access: job.tools.clone(),
                assigned_model: String::new(),
                workspace: workspace.clone(),
                state: AgentLifecycleState::Spawning,
                metrics: AgentMetrics::default(),
                last_error: String::new(),
            },
        );
        self.active_ids.insert(agent_id.clone());
        self.last_for_job.insert(job.id.clone(), agent_id.clone());

        SpawnDecision {
            agent_id,
            workspace,
            reused: false,
            replaced_previous,
        }
    }

    pub fn mark_active(&mut self, agent_id: &str, model: &str) {
        if let Some(a) = self.agents.get_mut(agent_id) {
            a.state = AgentLifecycleState::Active;
            if !model.trim().is_empty() {
                a.assigned_model = model.to_owned();
            }
        }
    }

    pub fn finish_agent(
        &mut self,
        agent_id: &str,
        model: &str,
        verified: bool,
        latency_ms: u64,
        tokens_in: u64,
        tokens_out: u64,
        error: &str,
    ) {
        self.active_ids.remove(agent_id);
        let Some(a) = self.agents.get_mut(agent_id) else {
            return;
        };
        if !model.trim().is_empty() {
            a.assigned_model = model.to_owned();
        }
        a.metrics.attempts += 1;
        a.metrics.total_latency_ms += latency_ms;
        a.metrics.tokens_in += tokens_in;
        a.metrics.tokens_out += tokens_out;
        if verified {
            a.metrics.verified_passes += 1;
            a.state = AgentLifecycleState::Completed;
            a.last_error.clear();
        } else {
            a.metrics.rejections += 1;
            a.state = AgentLifecycleState::Underperforming;
            a.last_error = super::text::preview(error, 300);
            if !a.assigned_model.is_empty() {
                let list = self.job_avoid_models.entry(a.job_id.clone()).or_default();
                let bare = a
                    .assigned_model
                    .split_whitespace()
                    .next()
                    .unwrap_or(&a.assigned_model)
                    .to_owned();
                if !list.contains(&bare) {
                    list.push(bare);
                }
            }
        }
    }

    /// The worker finished but its result could not be judged yet (verifier unreachable):
    /// free it without counting a pass or a rejection, and without avoiding its model.
    pub fn release_unjudged(
        &mut self,
        agent_id: &str,
        model: &str,
        latency_ms: u64,
        tokens_in: u64,
        tokens_out: u64,
    ) {
        self.active_ids.remove(agent_id);
        if let Some(a) = self.agents.get_mut(agent_id) {
            if !model.trim().is_empty() {
                a.assigned_model = model.to_owned();
            }
            a.metrics.total_latency_ms += latency_ms;
            a.metrics.tokens_in += tokens_in;
            a.metrics.tokens_out += tokens_out;
            a.state = AgentLifecycleState::WaitingResource;
        }
    }

    pub fn terminate_all(&mut self) {
        self.active_ids.clear();
        for a in self.agents.values_mut() {
            if matches!(
                a.state,
                AgentLifecycleState::Spawning
                    | AgentLifecycleState::Active
                    | AgentLifecycleState::WaitingResource
                    | AgentLifecycleState::Completed
            ) {
                a.state = AgentLifecycleState::Terminated;
            }
        }
    }

    pub fn snapshot(&self) -> Vec<ManagedAgent> {
        let mut list: Vec<_> = self.agents.values().cloned().collect();
        list.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job(id: &str) -> Job {
        Job {
            id: id.into(),
            role: "researcher".into(),
            task: "investigate item".into(),
            capability: "research".into(),
            tools: "read".into(),
            completion_criteria: vec!["source verified".into()],
            ..Default::default()
        }
    }

    #[test]
    fn replaces_underperforming_agent_and_tracks_avoided_model() {
        let dir = std::env::temp_dir();
        let mut f = AgentFactory::new("run1");
        let j = sample_job("j1");
        let d1 = f.allocate_worker(&dir, &j, true);
        assert!(!d1.reused);
        f.mark_active(&d1.agent_id, "prov:bad-model (score 1.0)");
        f.finish_agent(
            &d1.agent_id,
            "prov:bad-model",
            false,
            500,
            100,
            50,
            "wrong output",
        );
        assert!(f
            .avoid_models_for("j1")
            .iter()
            .any(|m| m == "prov:bad-model"));
        let d2 = f.allocate_worker(&dir, &j, true);
        assert!(!d2.reused);
        assert_ne!(d2.agent_id, d1.agent_id);
        assert_eq!(d2.replaced_previous.as_deref(), Some(d1.agent_id.as_str()));
        assert_eq!(
            f.snapshot()
                .iter()
                .find(|a| a.agent_id == d1.agent_id)
                .unwrap()
                .state,
            AgentLifecycleState::Replaced
        );
    }

    #[test]
    fn reuses_compatible_verified_idle_agent() {
        let dir = std::env::temp_dir();
        let mut f = AgentFactory::new("run2");
        let j1 = sample_job("j1");
        let j2 = sample_job("j2");
        let d1 = f.allocate_worker(&dir, &j1, true);
        f.finish_agent(&d1.agent_id, "prov:good", true, 120, 80, 40, "");
        let d2 = f.allocate_worker(&dir, &j2, true);
        assert!(d2.reused);
        assert_eq!(d2.agent_id, d1.agent_id);
        f.terminate_all();
        assert_eq!(f.snapshot()[0].state, AgentLifecycleState::Terminated);
    }
}
