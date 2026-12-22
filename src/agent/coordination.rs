//! Deterministic DAG validation, hierarchical manager verification, process-wide
//! shared/exclusive atomic resource ownership with wait-for deadlock detection,
//! and optimistic file versioning / concurrent modification tracking.
//!
//! A lease expiring revokes its holder's validity, but does NOT hand its resources
//! to a second worker while the first guard is alive. Arbitrary OS tools cannot
//! enforce fencing tokens, so expiry alone would make concurrent writes unsafe.
//! The caller must cancel/join its tools before dropping a guard.

use anyhow::{bail, Context, Result};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub const MAX_JOBS: usize = 64;
pub const MAX_MANAGERS: usize = 24;
pub const MAX_MANAGER_DEPTH: usize = 4;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ResourceMode {
    #[default]
    Exclusive,
    Shared,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ObjectiveAnalysis {
    #[serde(default)]
    pub complexity: String, // "lightweight" | "moderate" | "complex"
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub deliverables: Vec<String>,
    #[serde(default)]
    pub constraints: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ManagerSpec {
    pub id: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub parent_manager: Option<String>,
    #[serde(default)]
    pub objective: String,
    #[serde(default)]
    pub completion_criteria: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PlanEstimate {
    #[serde(default)]
    pub estimated_tokens: u64,
    #[serde(default)]
    pub estimated_cost_usd: f64,
    #[serde(default)]
    pub required_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub role: String,
    pub task: String,
    #[serde(default, alias = "depends_on")]
    pub deps: Vec<String>,
    #[serde(default)]
    pub resources: Vec<String>,
    #[serde(default)]
    pub resource_modes: HashMap<String, ResourceMode>,
    #[serde(default)]
    pub capability: String,
    #[serde(default = "read_tools")]
    pub tools: String,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub completion_criteria: Vec<String>,
    #[serde(default)]
    pub manager: Option<String>,
    #[serde(default)]
    pub expected_output: String,
    #[serde(default)]
    pub required_tools: Vec<String>,
    #[serde(default)]
    pub estimated_tokens: u64,
    /// Checked by code when the worker finishes, before any model judges the result.
    #[serde(default)]
    pub checks: Vec<super::workmethod::Check>,
    /// "signed_in": works in the user's own browser session, one such job at a time.
    #[serde(default)]
    pub session: String,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            id: String::new(),
            role: String::new(),
            task: String::new(),
            deps: Vec::new(),
            resources: Vec::new(),
            resource_modes: HashMap::new(),
            capability: "general".into(),
            tools: read_tools(),
            priority: 0,
            completion_criteria: Vec::new(),
            manager: None,
            expected_output: String::new(),
            required_tools: Vec::new(),
            estimated_tokens: 0,
            checks: Vec::new(),
            session: String::new(),
        }
    }
}

fn read_tools() -> String {
    "read".into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Plan {
    pub jobs: Vec<Job>,
    #[serde(default)]
    pub analysis: Option<ObjectiveAnalysis>,
    #[serde(default)]
    pub managers: Vec<ManagerSpec>,
    #[serde(default)]
    pub estimate: Option<PlanEstimate>,
}

impl Plan {
    /// Normalize optional manager entries so referenced job `manager` labels exist in `managers`.
    pub fn normalize_hierarchy(&mut self) {
        let mut seen: HashSet<String> = self.managers.iter().map(|m| m.id.clone()).collect();
        let mut to_add = Vec::new();
        for j in &self.jobs {
            if let Some(m) = j
                .manager
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if seen.insert(m.to_owned()) {
                    to_add.push(ManagerSpec {
                        id: m.to_owned(),
                        role: format!("Task Manager for {m}"),
                        parent_manager: None,
                        objective: format!("Coordinate, verify, and consolidate '{m}' subtasks"),
                        completion_criteria: vec![format!(
                            "All subtasks under manager '{m}' verified"
                        )],
                    });
                }
            }
        }
        for m in to_add {
            if self.managers.len() < MAX_MANAGERS {
                self.managers.push(m);
            }
        }
        // Populate aggregate estimates if planner omitted them.
        if self.estimate.is_none() {
            let mut tools = Vec::new();
            let mut est_tokens: u64 = 0;
            for j in &self.jobs {
                est_tokens = est_tokens.saturating_add(if j.estimated_tokens > 0 {
                    j.estimated_tokens
                } else {
                    4_000
                });
                for t in &j.required_tools {
                    if !tools.contains(t) {
                        tools.push(t.clone());
                    }
                }
            }
            // Account for verifier + planner/manager overhead conservatively.
            est_tokens = est_tokens.saturating_add((self.jobs.len() as u64) * 2_500);
            self.estimate = Some(PlanEstimate {
                estimated_tokens: est_tokens,
                estimated_cost_usd: (est_tokens as f64 / 1_000_000.0) * 6.0,
                required_tools: tools,
            });
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.jobs.is_empty() || self.jobs.len() > MAX_JOBS {
            bail!("plan must contain 1..={MAX_JOBS} jobs");
        }
        let mut ids = HashSet::new();
        for j in &self.jobs {
            if j.id.is_empty()
                || j.id.len() > 128
                || !j
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            {
                bail!("job ID must be 1..128 ASCII letters, digits, '_' or '-'");
            }
            if !ids.insert(j.id.as_str()) {
                bail!("duplicate job ID: {}", j.id);
            }
            if j.role.trim().is_empty() || j.task.trim().is_empty() || j.task.len() > 100_000 {
                bail!("job {} requires a role and bounded nonempty task", j.id);
            }
            if !matches!(j.tools.as_str(), "none" | "read" | "read_only" | "all") {
                bail!("job {} has invalid tool access", j.id);
            }
            if j.completion_criteria.is_empty()
                || j.completion_criteria.len() > 32
                || j.completion_criteria
                    .iter()
                    .any(|s| s.trim().is_empty() || s.len() > 8192)
            {
                bail!("job {} requires 1..32 nonempty completion criteria", j.id);
            }
            if j.resources.len() > 64
                || j.resources
                    .iter()
                    .any(|r| r.trim().is_empty() || r.len() > 4096)
            {
                bail!("job {} has invalid resources", j.id);
            }
            if j.deps.len() > MAX_JOBS {
                bail!("too many dependencies for {}", j.id);
            }
            let unique: HashSet<_> = j.deps.iter().collect();
            if unique.len() != j.deps.len() {
                bail!("duplicate dependencies for {}", j.id);
            }
        }
        for j in &self.jobs {
            for d in &j.deps {
                if d == &j.id || !ids.contains(d.as_str()) {
                    bail!("job {} has self or unknown dependency {d}", j.id);
                }
            }
        }
        self.validate_managers()?;
        let mut done = HashSet::new();
        loop {
            let before = done.len();
            for j in &self.jobs {
                if j.deps.iter().all(|d| done.contains(d)) {
                    done.insert(j.id.clone());
                }
            }
            if done.len() == self.jobs.len() {
                return Ok(());
            }
            if done.len() == before {
                bail!("plan contains a dependency cycle");
            }
        }
    }

    pub fn validate_managers(&self) -> Result<()> {
        if self.managers.len() > MAX_MANAGERS {
            bail!("plan exceeds max {MAX_MANAGERS} managers");
        }
        let mut mgr_ids = HashSet::new();
        for m in &self.managers {
            if m.id.trim().is_empty() || m.id.len() > 128 {
                bail!("manager ID must be 1..128 chars");
            }
            if !mgr_ids.insert(m.id.as_str()) {
                bail!("duplicate manager ID: {}", m.id);
            }
        }
        let by_id: HashMap<&str, &ManagerSpec> =
            self.managers.iter().map(|m| (m.id.as_str(), m)).collect();
        for m in &self.managers {
            let mut cur = m.parent_manager.as_deref();
            let mut depth = 0usize;
            let mut seen = HashSet::from([m.id.as_str()]);
            while let Some(pid) = cur {
                if !by_id.contains_key(pid) {
                    bail!("manager {} references unknown parent manager {pid}", m.id);
                }
                if !seen.insert(pid) {
                    bail!("manager hierarchy contains a cycle involving {pid}");
                }
                depth += 1;
                if depth > MAX_MANAGER_DEPTH {
                    bail!("manager hierarchy exceeds depth limit ({MAX_MANAGER_DEPTH})");
                }
                cur = by_id[pid].parent_manager.as_deref();
            }
        }
        Ok(())
    }

    /// Topological order of managers (leaf sub-managers first, root managers last) so
    /// sub-managers consolidate before parent Task Managers.
    pub fn managers_bottom_up(&self) -> Vec<ManagerSpec> {
        let by_id: HashMap<&str, &ManagerSpec> =
            self.managers.iter().map(|m| (m.id.as_str(), m)).collect();
        let depth_of = |id: &str| -> usize {
            let mut d = 0usize;
            let mut cur = by_id.get(id).and_then(|m| m.parent_manager.as_deref());
            let mut guard = 0usize;
            while let Some(p) = cur {
                d += 1;
                guard += 1;
                if guard > MAX_MANAGER_DEPTH {
                    break;
                }
                cur = by_id.get(p).and_then(|m| m.parent_manager.as_deref());
            }
            d
        };
        let mut list = self.managers.clone();
        list.sort_by(|a, b| {
            depth_of(&b.id)
                .cmp(&depth_of(&a.id))
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    /// Only independently verified completions should be included in `completed`.
    pub fn ready<'a>(
        &'a self,
        completed: &HashSet<String>,
        running: &HashSet<String>,
    ) -> Vec<&'a Job> {
        let mut ready: Vec<_> = self
            .jobs
            .iter()
            .filter(|j| {
                !completed.contains(&j.id)
                    && !running.contains(&j.id)
                    && j.deps.iter().all(|d| completed.contains(d))
            })
            .collect();
        ready.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
        ready
    }

    /// Transitive dependants, used to invalidate only affected work on replanning.
    pub fn descendants(&self, id: &str) -> HashSet<String> {
        let mut affected = HashSet::from([id.to_owned()]);
        loop {
            let before = affected.len();
            for j in &self.jobs {
                if j.deps.iter().any(|d| affected.contains(d)) {
                    affected.insert(j.id.clone());
                }
            }
            if before == affected.len() {
                break;
            }
        }
        affected.remove(id);
        affected
    }

    /// Dynamically restructure `target_id` with `replacement_jobs` (one revised node or a multi-step
    /// replacement subgraph). Preserves upstream dependencies of `target_id`, rewires downstream
    /// dependants to the leaf node(s) of `replacement_jobs`, validates the resulting DAG atomically,
    /// and returns the set of transitive dependant IDs that were invalidated.
    pub fn replan_subgraph(
        &mut self,
        target_id: &str,
        mut replacement_jobs: Vec<Job>,
    ) -> Result<HashSet<String>> {
        if replacement_jobs.is_empty() {
            bail!("replacement subgraph must contain at least one job");
        }
        let target_idx = self
            .jobs
            .iter()
            .position(|j| j.id == target_id)
            .with_context(|| format!("unknown target job {target_id} for replanning"))?;
        let orig_deps = self.jobs[target_idx].deps.clone();
        let orig_manager = self.jobs[target_idx].manager.clone();
        let descendants = self.descendants(target_id);

        let replacement_ids: HashSet<String> =
            replacement_jobs.iter().map(|j| j.id.clone()).collect();
        if replacement_ids.len() != replacement_jobs.len() {
            bail!("duplicate job IDs in replacement subgraph");
        }
        // Any replacement root with empty internal deps inherits `target_id`'s upstream deps.
        for rj in &mut replacement_jobs {
            if rj.deps.iter().all(|d| !replacement_ids.contains(d)) {
                for dep in &orig_deps {
                    if !rj.deps.contains(dep) {
                        rj.deps.push(dep.clone());
                    }
                }
            }
            if rj.manager.is_none() {
                rj.manager = orig_manager.clone();
            }
        }

        // Leaf jobs of replacement_jobs (not depended on by any other replacement job).
        let depended_within: HashSet<String> = replacement_jobs
            .iter()
            .flat_map(|j| {
                j.deps
                    .iter()
                    .filter(|d| replacement_ids.contains(*d))
                    .cloned()
            })
            .collect();
        let leaves: Vec<String> = replacement_jobs
            .iter()
            .filter(|j| !depended_within.contains(&j.id))
            .map(|j| j.id.clone())
            .collect();
        let leaves = if leaves.is_empty() {
            vec![replacement_jobs.last().unwrap().id.clone()]
        } else {
            leaves
        };

        let mut candidate = self.clone();
        candidate.jobs.remove(target_idx);
        let existing_ids: HashSet<String> = candidate.jobs.iter().map(|j| j.id.clone()).collect();
        for rj in &replacement_jobs {
            if existing_ids.contains(&rj.id) {
                bail!(
                    "replacement job ID {} collides with existing plan job",
                    rj.id
                );
            }
        }
        for job in &mut candidate.jobs {
            if job.deps.iter().any(|d| d == target_id) {
                job.deps.retain(|d| d != target_id);
                for leaf in &leaves {
                    if !job.deps.contains(leaf) {
                        job.deps.push(leaf.clone());
                    }
                }
            }
        }
        candidate.jobs.extend(replacement_jobs);
        candidate.normalize_hierarchy();
        candidate.validate()?;
        *self = candidate;
        Ok(descendants)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LeaseSnapshot {
    pub resource: String,
    pub owner: String,
    pub token: u64,
    pub mode: ResourceMode,
    pub expired: bool,
    pub remaining_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CoordinatorMetrics {
    pub acquisitions: u64,
    pub shared_acquisitions: u64,
    pub exclusive_acquisitions: u64,
    pub contentions: u64,
    pub deadlocks_prevented: u64,
    pub total_wait_ms: u64,
    pub active_leases: usize,
    pub waiting_owners: usize,
}

#[derive(Debug, Clone)]
pub struct ResourceRequest {
    pub resource: String,
    pub mode: ResourceMode,
}

struct Lease {
    owner: String,
    token: u64,
    mode: ResourceMode,
    expires: Instant,
}

#[derive(Default)]
struct State {
    /// resource -> active leases holding it (1 Exclusive OR >=1 Shared)
    locks: HashMap<String, Vec<Lease>>,
    /// waiting owner -> normalized resources currently blocked on
    waiting_for: HashMap<String, Vec<(String, ResourceMode)>>,
    next_token: u64,
    metrics: CoordinatorMetrics,
}

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Clone, Default)]
pub struct ResourceCoordinator {
    inner: Arc<Inner>,
}

pub static RESOURCE_COORDINATOR: Lazy<ResourceCoordinator> =
    Lazy::new(ResourceCoordinator::default);

/// Resource identifiers are case insensitive and slash normalized. File paths
/// must be absolute/canonicalized by the tool adapter before reaching this layer;
/// this name service cannot resolve symlinks, drive aliases or filesystem IDs.
pub fn normalize_resource(resource: &str) -> String {
    resource
        .trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

fn overlaps(a: &str, b: &str) -> bool {
    a == "*"
        || b == "*"
        || a == b
        || a.strip_prefix(b).is_some_and(|s| s.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|s| s.starts_with('/'))
}

fn conflicts(req_name: &str, req_mode: ResourceMode, existing: &Lease) -> bool {
    if !overlaps(req_name, &existing.resource_placeholder()) {
        return false;
    }
    let _ = existing;
    req_mode == ResourceMode::Exclusive || existing.mode == ResourceMode::Exclusive
}

trait LeaseExt {
    fn resource_placeholder(&self) -> &str;
}
impl LeaseExt for Lease {
    fn resource_placeholder(&self) -> &str {
        ""
    }
}

fn conflicts_on(req_mode: ResourceMode, held: &[Lease]) -> bool {
    held.iter()
        .any(|l| req_mode == ResourceMode::Exclusive || l.mode == ResourceMode::Exclusive)
}

fn blocking_holders<'a>(
    locks: &'a HashMap<String, Vec<Lease>>,
    owner: &str,
    names: &[(String, ResourceMode)],
) -> HashSet<String> {
    let mut blockers = HashSet::new();
    for (req_name, req_mode) in names {
        for (held_name, leases) in locks {
            if overlaps(req_name, held_name) && conflicts_on(*req_mode, leases) {
                for l in leases {
                    if l.owner != owner {
                        blockers.insert(l.owner.clone());
                    }
                }
            }
        }
    }
    blockers
}

/// Detect cycle in Wait-For Graph: `owner -> blockers -> ... -> owner`.
fn creates_wait_cycle(
    locks: &HashMap<String, Vec<Lease>>,
    waiting_for: &HashMap<String, Vec<(String, ResourceMode)>>,
    owner: &str,
    requested: &[(String, ResourceMode)],
) -> bool {
    let initial = blocking_holders(locks, owner, requested);
    if initial.is_empty() {
        return false;
    }
    let mut visited = HashSet::new();
    let mut queue: VecDeque<String> = initial.into_iter().collect();
    while let Some(holder) = queue.pop_front() {
        if holder == owner {
            return true;
        }
        if !visited.insert(holder.clone()) {
            continue;
        }
        if let Some(reqs) = waiting_for.get(&holder) {
            for next in blocking_holders(locks, &holder, reqs) {
                if !visited.contains(&next) {
                    queue.push_back(next);
                }
            }
        }
    }
    false
}

impl ResourceCoordinator {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Acquire the complete set (defaulting to Exclusive) or none, eliminating hold-and-wait deadlocks.
    #[cfg(test)]
    pub async fn acquire(
        &self,
        owner: &str,
        resources: &[String],
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> Result<LeaseGuard> {
        self.acquire_with_lease(owner, resources, cancel, timeout, Duration::from_secs(300))
            .await
    }

    pub async fn acquire_with_lease(
        &self,
        owner: &str,
        resources: &[String],
        cancel: &CancellationToken,
        timeout: Duration,
        lease_duration: Duration,
    ) -> Result<LeaseGuard> {
        let reqs: Vec<ResourceRequest> = resources
            .iter()
            .map(|r| ResourceRequest {
                resource: r.clone(),
                mode: ResourceMode::Exclusive,
            })
            .collect();
        self.acquire_modes_with_lease(owner, &reqs, cancel, timeout, lease_duration)
            .await
    }

    pub async fn acquire_modes_with_lease(
        &self,
        owner: &str,
        resources: &[ResourceRequest],
        cancel: &CancellationToken,
        timeout: Duration,
        lease_duration: Duration,
    ) -> Result<LeaseGuard> {
        if owner.trim().is_empty() || lease_duration.is_zero() || timeout.is_zero() {
            bail!("owner, positive timeout and positive lease duration required");
        }
        let _ = conflicts; // keep signature clean
        let mut collapsed: BTreeMap<String, ResourceMode> = BTreeMap::new();
        for r in resources {
            let norm = normalize_resource(&r.resource);
            if norm.is_empty() {
                bail!("empty resource identifier");
            }
            collapsed
                .entry(norm)
                .and_modify(|m| {
                    if r.mode == ResourceMode::Exclusive {
                        *m = ResourceMode::Exclusive;
                    }
                })
                .or_insert(r.mode);
        }
        let reqs: Vec<(String, ResourceMode)> = collapsed.into_iter().collect();
        let start = Instant::now();
        let deadline = tokio::time::Instant::now() + timeout;
        let mut recorded_contention = false;

        loop {
            let changed = self.inner.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if cancel.is_cancelled() {
                let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
                st.waiting_for.remove(owner);
                bail!("resource acquisition cancelled");
            }
            if tokio::time::Instant::now() >= deadline {
                let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
                st.waiting_for.remove(owner);
                bail!("resource acquisition timed out");
            }
            {
                let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
                let blockers = blocking_holders(&state.locks, owner, &reqs);
                // Check self-overlap conflict only if owner doesn't already hold Exclusive vs Exclusive separately:
                let conflict = !blockers.is_empty()
                    || reqs.iter().any(|(req_name, req_mode)| {
                        state.locks.iter().any(|(held_name, leases)| {
                            overlaps(req_name, held_name)
                                && leases.iter().any(|l| {
                                    l.owner == owner
                                        && (*req_mode == ResourceMode::Exclusive
                                            || l.mode == ResourceMode::Exclusive)
                                })
                        })
                    });

                if !conflict {
                    state.waiting_for.remove(owner);
                    state.next_token = state
                        .next_token
                        .checked_add(1)
                        .ok_or_else(|| anyhow::anyhow!("resource fencing token exhausted"))?;
                    let token = state.next_token;
                    let expires = Instant::now()
                        .checked_add(lease_duration)
                        .ok_or_else(|| anyhow::anyhow!("lease duration overflow"))?;
                    for (r, mode) in &reqs {
                        state.locks.entry(r.clone()).or_default().push(Lease {
                            owner: owner.to_owned(),
                            token,
                            mode: *mode,
                            expires,
                        });
                    }
                    state.metrics.acquisitions += 1;
                    if reqs.iter().any(|(_, m)| *m == ResourceMode::Exclusive) {
                        state.metrics.exclusive_acquisitions += 1;
                    } else {
                        state.metrics.shared_acquisitions += 1;
                    }
                    state.metrics.total_wait_ms += start.elapsed().as_millis() as u64;
                    let names: Vec<String> = reqs.iter().map(|(r, _)| r.clone()).collect();
                    return Ok(LeaseGuard {
                        inner: self.inner.clone(),
                        names,
                        token,
                        expires,
                    });
                }

                if creates_wait_cycle(&state.locks, &state.waiting_for, owner, &reqs) {
                    state.waiting_for.remove(owner);
                    state.metrics.deadlocks_prevented += 1;
                    bail!("deadlock avoided: wait-for cycle detected involving owner `{owner}`");
                }
                state.waiting_for.insert(owner.to_owned(), reqs.clone());
                if !recorded_contention {
                    state.metrics.contentions += 1;
                    recorded_contention = true;
                }
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
                    st.waiting_for.remove(owner);
                    bail!("resource acquisition cancelled");
                }
                _ = tokio::time::sleep_until(deadline) => {
                    let mut st = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
                    st.waiting_for.remove(owner);
                    bail!("resource acquisition timed out");
                }
                _ = &mut changed => {},
            }
        }
    }

    pub fn snapshot(&self) -> Vec<LeaseSnapshot> {
        let state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        let mut result = Vec::new();
        for (r, leases) in &state.locks {
            for l in leases {
                result.push(LeaseSnapshot {
                    resource: r.clone(),
                    owner: l.owner.clone(),
                    token: l.token,
                    mode: l.mode,
                    expired: now >= l.expires,
                    remaining_ms: l
                        .expires
                        .saturating_duration_since(now)
                        .as_millis()
                        .min(u64::MAX as u128) as u64,
                });
            }
        }
        result.sort_by(|a, b| {
            a.resource
                .cmp(&b.resource)
                .then_with(|| a.token.cmp(&b.token))
        });
        result
    }

    pub fn metrics(&self) -> CoordinatorMetrics {
        let state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut m = state.metrics.clone();
        m.active_leases = state.locks.values().map(Vec::len).sum();
        m.waiting_owners = state.waiting_for.len();
        m
    }
}

pub struct LeaseGuard {
    inner: Arc<Inner>,
    names: Vec<String>,
    token: u64,
    /// Checked by `check_valid` (tests); the coordinator keeps its own copy per lease.
    #[cfg_attr(not(test), allow(dead_code))]
    expires: Instant,
}

impl LeaseGuard {
    #[cfg(test)]
    pub fn token(&self) -> u64 {
        self.token
    }

    #[cfg(test)]
    pub fn check_valid(&self) -> Result<()> {
        if Instant::now() >= self.expires {
            bail!("resource lease expired; stop tools before releasing ownership");
        }
        let state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        if self.names.iter().any(|r| {
            !state
                .locks
                .get(r)
                .is_some_and(|leases| leases.iter().any(|l| l.token == self.token))
        }) {
            bail!("resource fencing token no longer owns its resource set");
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn renew(&mut self, duration: Duration) -> Result<()> {
        self.check_valid()?;
        if duration.is_zero() {
            bail!("lease renewal must have positive duration");
        }
        let expires = Instant::now()
            .checked_add(duration)
            .ok_or_else(|| anyhow::anyhow!("lease duration overflow"))?;
        let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        for r in &self.names {
            if let Some(leases) = state.locks.get_mut(r) {
                for l in leases.iter_mut().filter(|l| l.token == self.token) {
                    l.expires = expires;
                }
            }
        }
        self.expires = expires;
        Ok(())
    }
}

impl Drop for LeaseGuard {
    fn drop(&mut self) {
        let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        for r in &self.names {
            if let Some(leases) = state.locks.get_mut(r) {
                leases.retain(|l| l.token != self.token);
                if leases.is_empty() {
                    state.locks.remove(r);
                }
            }
        }
        drop(state);
        self.inner.changed.notify_waiters();
    }
}

// ── File Versioning & Concurrent Modification Detection ────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileVersion {
    pub path: String,
    pub version: u64,
    pub sha256: String,
    pub bytes: u64,
    pub last_owner: String,
    pub updated_ms: i64,
}

#[derive(Default)]
struct VersionState {
    files: HashMap<String, FileVersion>,
    /// Per `(normalized_path, owner)` the hash last seen by that owner.
    seen: HashMap<(String, String), (u64, String)>,
}

#[derive(Clone, Default)]
pub struct FileVersionTracker {
    inner: Arc<Mutex<VersionState>>,
}

pub static FILE_VERSIONS: Lazy<FileVersionTracker> = Lazy::new(FileVersionTracker::default);

fn norm_file_key(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/")
        .to_lowercase()
}

fn disk_digest(path: &Path) -> Result<Option<(String, u64)>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some((super::text::sha256_hex(&bytes), bytes.len() as u64))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

impl FileVersionTracker {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn observe_read(&self, path: &Path, owner: &str) -> Result<Option<FileVersion>> {
        let key = norm_file_key(path);
        let Some((hash, len)) = disk_digest(path)? else {
            return Ok(None);
        };
        let now = chrono::Utc::now().timestamp_millis();
        let mut st = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let ver = match st.files.get_mut(&key) {
            Some(v) => {
                if v.sha256 != hash {
                    v.version += 1;
                    v.sha256 = hash.clone();
                    v.bytes = len;
                    v.updated_ms = now;
                    v.last_owner = "external".into();
                }
                v.clone()
            }
            None => {
                let entry = FileVersion {
                    path: key.clone(),
                    version: 1,
                    sha256: hash.clone(),
                    bytes: len,
                    last_owner: owner.to_owned(),
                    updated_ms: now,
                };
                st.files.insert(key.clone(), entry.clone());
                entry
            }
        };
        st.seen.insert((key, owner.to_owned()), (ver.version, hash));
        Ok(Some(ver))
    }

    pub fn prepare_write(
        &self,
        path: &Path,
        owner: &str,
        expected_version: Option<u64>,
        expected_sha256: Option<&str>,
    ) -> Result<()> {
        let key = norm_file_key(path);
        let on_disk = disk_digest(path)?;
        let mut st = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((disk_hash, disk_len)) = &on_disk {
            // Reconcile if modified externally outside tracker.
            let now = chrono::Utc::now().timestamp_millis();
            match st.files.get_mut(&key) {
                Some(v) if v.sha256 != *disk_hash => {
                    v.version += 1;
                    v.sha256 = disk_hash.clone();
                    v.bytes = *disk_len;
                    v.last_owner = "external".into();
                    v.updated_ms = now;
                }
                None => {
                    st.files.insert(
                        key.clone(),
                        FileVersion {
                            path: key.clone(),
                            version: 1,
                            sha256: disk_hash.clone(),
                            bytes: *disk_len,
                            last_owner: "external".into(),
                            updated_ms: now,
                        },
                    );
                }
                _ => {}
            }
            let cur = st.files.get(&key).expect("tracked file exists");
            if let Some(exp_v) = expected_version {
                if cur.version != exp_v {
                    bail!(
                        "concurrent file modification conflict on {}: expected version {exp_v}, current version is {} (last updated by `{}`). Re-read the file before writing.",
                        path.display(), cur.version, cur.last_owner
                    );
                }
            }
            if let Some(exp_h) = expected_sha256.filter(|s| !s.trim().is_empty()) {
                if cur.sha256 != exp_h.to_ascii_lowercase() {
                    bail!(
                        "concurrent file modification conflict on {}: file digest changed on disk (current v{}, sha256={}). Re-read before overwriting.",
                        path.display(), cur.version, &cur.sha256[..12.min(cur.sha256.len())]
                    );
                }
            }
            if let Some((seen_v, seen_h)) = st.seen.get(&(key.clone(), owner.to_owned())) {
                if *seen_h != cur.sha256 || *seen_v != cur.version {
                    bail!(
                        "concurrent file modification conflict on {}: file changed from v{} to v{} by `{}` since agent `{owner}` last read it. Re-read before editing.",
                        path.display(), seen_v, cur.version, cur.last_owner
                    );
                }
            }
        } else if let Some(exp_v) = expected_version {
            if exp_v != 0 {
                bail!(
                    "concurrent file conflict: expected version {exp_v}, but {} does not exist yet",
                    path.display()
                );
            }
        }
        Ok(())
    }

    pub fn commit_write(&self, path: &Path, owner: &str, bytes: &[u8]) -> FileVersion {
        let key = norm_file_key(path);
        let hash = super::text::sha256_hex(bytes);
        let now = chrono::Utc::now().timestamp_millis();
        let mut st = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let ver = match st.files.get_mut(&key) {
            Some(v) => {
                v.version += 1;
                v.sha256 = hash.clone();
                v.bytes = bytes.len() as u64;
                v.last_owner = owner.to_owned();
                v.updated_ms = now;
                v.clone()
            }
            None => {
                let entry = FileVersion {
                    path: key.clone(),
                    version: 1,
                    sha256: hash.clone(),
                    bytes: bytes.len() as u64,
                    last_owner: owner.to_owned(),
                    updated_ms: now,
                };
                st.files.insert(key.clone(), entry.clone());
                entry
            }
        };
        st.seen.insert((key, owner.to_owned()), (ver.version, hash));
        ver
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, deps: &[&str]) -> Job {
        Job {
            id: id.into(),
            role: "worker".into(),
            task: "do task".into(),
            deps: deps.iter().map(|s| (*s).into()).collect(),
            resources: vec![],
            capability: "general".into(),
            tools: "read".into(),
            priority: 0,
            completion_criteria: vec!["evidence exists".into()],
            manager: None,
            ..Default::default()
        }
    }

    #[test]
    fn rejects_invalid_dags_and_accepts_diamond() {
        let p = Plan {
            jobs: vec![
                job("a", &[]),
                job("b", &["a"]),
                job("c", &["a"]),
                job("d", &["b", "c"]),
            ],
            ..Default::default()
        };
        p.validate().unwrap();
        assert_eq!(p.descendants("a").len(), 3);
        for jobs in [
            vec![],
            vec![job("a", &[]), job("a", &[])],
            vec![job("a", &["missing"])],
            vec![job("a", &["a"])],
            vec![job("a", &["b"]), job("b", &["a"])],
        ] {
            assert!(Plan {
                jobs,
                ..Default::default()
            }
            .validate()
            .is_err());
        }
    }

    #[test]
    fn replan_subgraph_rewires_dependents_and_invalidates_descendants() {
        let mut p = Plan {
            jobs: vec![job("a", &[]), job("b", &["a"]), job("c", &["b"])],
            ..Default::default()
        };
        let mut sub1 = job("b_prep", &[]);
        let mut sub2 = job("b_exec", &["b_prep"]);
        sub1.manager = Some("recovery".into());
        sub2.manager = Some("recovery".into());
        let invalidated = p.replan_subgraph("b", vec![sub1, sub2]).unwrap();
        assert_eq!(invalidated, HashSet::from(["c".to_owned()]));
        p.validate().unwrap();
        let b_prep = p.jobs.iter().find(|j| j.id == "b_prep").unwrap();
        assert_eq!(b_prep.deps, vec!["a"]);
        let c = p.jobs.iter().find(|j| j.id == "c").unwrap();
        assert_eq!(c.deps, vec!["b_exec"]);
        assert!(p.managers.iter().any(|m| m.id == "recovery"));
    }

    #[test]
    fn readiness_requires_verified_dependencies_and_prioritizes() {
        let mut high = job("b", &["a"]);
        high.priority = 9;
        let p = Plan {
            jobs: vec![job("a", &[]), high, job("c", &["a"])],
            ..Default::default()
        };
        assert_eq!(
            p.ready(&HashSet::new(), &HashSet::from(["a".into()])).len(),
            0
        );
        let ids: Vec<_> = p
            .ready(&HashSet::from(["a".into()]), &HashSet::new())
            .into_iter()
            .map(|j| j.id.as_str())
            .collect();
        assert_eq!(ids, ["b", "c"]);
    }

    #[tokio::test]
    async fn shared_readers_run_concurrently_while_exclusive_writer_blocks() {
        let c = ResourceCoordinator::new();
        let cancel = CancellationToken::new();
        let r1 = c
            .acquire_modes_with_lease(
                "reader-1",
                &[ResourceRequest {
                    resource: "file:doc.txt".into(),
                    mode: ResourceMode::Shared,
                }],
                &cancel,
                Duration::from_secs(1),
                Duration::from_secs(10),
            )
            .await
            .unwrap();
        let r2 = c
            .acquire_modes_with_lease(
                "reader-2",
                &[ResourceRequest {
                    resource: "file:doc.txt".into(),
                    mode: ResourceMode::Shared,
                }],
                &cancel,
                Duration::from_secs(1),
                Duration::from_secs(10),
            )
            .await
            .unwrap();
        assert_eq!(c.snapshot().len(), 2);
        // Exclusive writer cannot enter while readers hold Shared leases.
        assert!(c
            .acquire(
                "writer",
                &["file:doc.txt".into()],
                &cancel,
                Duration::from_millis(15)
            )
            .await
            .is_err());
        drop((r1, r2));
        let w = c
            .acquire(
                "writer",
                &["file:doc.txt".into()],
                &cancel,
                Duration::from_secs(1),
            )
            .await
            .unwrap();
        // Reader cannot enter while Exclusive writer holds lease.
        assert!(c
            .acquire_modes_with_lease(
                "reader-3",
                &[ResourceRequest {
                    resource: "file:doc.txt".into(),
                    mode: ResourceMode::Shared
                }],
                &cancel,
                Duration::from_millis(15),
                Duration::from_secs(10)
            )
            .await
            .is_err());
        drop(w);
        assert!(c.metrics().deadlocks_prevented == 0);
    }

    #[tokio::test]
    async fn wait_for_cycle_deadlock_is_detected_and_prevented_immediately() {
        let c = ResourceCoordinator::new();
        let cancel = CancellationToken::new();
        let _a = c
            .acquire(
                "owner-a",
                &["res:one".into()],
                &cancel,
                Duration::from_secs(1),
            )
            .await
            .unwrap();
        let _b = c
            .acquire(
                "owner-b",
                &["res:two".into()],
                &cancel,
                Duration::from_secs(1),
            )
            .await
            .unwrap();
        let c1 = c.clone();
        let k1 = cancel.clone();
        let wait_a = tokio::spawn(async move {
            c1.acquire("owner-a", &["res:two".into()], &k1, Duration::from_secs(2))
                .await
        });
        tokio::time::sleep(Duration::from_millis(15)).await;
        // owner-b asking for res:one closes the cycle owner-a -> owner-b -> owner-a!
        let err = c
            .acquire(
                "owner-b",
                &["res:one".into()],
                &cancel,
                Duration::from_secs(2),
            )
            .await
            .err()
            .unwrap();
        assert!(format!("{err:#}").contains("deadlock"));
        assert!(c.metrics().deadlocks_prevented >= 1);
        cancel.cancel();
        let _ = wait_a.await;
    }

    #[test]
    fn file_version_tracker_detects_concurrent_modification() {
        let dir = std::env::temp_dir().join(format!("ghost-fver-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("shared.txt");
        std::fs::write(&f, "v1 content").unwrap();
        let tracker = FileVersionTracker::new();
        let v1_a = tracker.observe_read(&f, "agent-a").unwrap().unwrap();
        let _v1_b = tracker.observe_read(&f, "agent-b").unwrap().unwrap();
        assert_eq!(v1_a.version, 1);
        // Agent A writes cleanly.
        tracker
            .prepare_write(&f, "agent-a", Some(1), Some(&v1_a.sha256))
            .unwrap();
        std::fs::write(&f, "v2 by a").unwrap();
        let v2 = tracker.commit_write(&f, "agent-a", b"v2 by a");
        assert_eq!(v2.version, 2);
        // Agent B still believes version is 1 -> must fail with concurrent modification conflict!
        let err = tracker
            .prepare_write(&f, "agent-b", None, None)
            .unwrap_err();
        assert!(format!("{err:#}").contains("conflict"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn atomic_acquisition_never_partially_holds_resources() {
        let c = ResourceCoordinator::new();
        let cancel = CancellationToken::new();
        let a = c
            .acquire("first", &["a".into()], &cancel, Duration::from_secs(1))
            .await
            .unwrap();
        assert!(c
            .acquire(
                "second",
                &["b".into(), "a".into()],
                &cancel,
                Duration::from_millis(5)
            )
            .await
            .is_err());
        assert_eq!(c.snapshot().len(), 1);
        let b = c
            .acquire("third", &["b".into()], &cancel, Duration::from_secs(1))
            .await
            .unwrap();
        drop((a, b));
        assert!(c.snapshot().is_empty());
    }

    #[tokio::test]
    async fn reversed_resource_order_has_no_deadlock_and_tokens_increase() {
        let c = ResourceCoordinator::new();
        let cancel = CancellationToken::new();
        let first = c
            .acquire(
                "first",
                &["a".into(), "b".into()],
                &cancel,
                Duration::from_secs(1),
            )
            .await
            .unwrap();
        let first_token = first.token();
        let other = c.clone();
        let child = cancel.clone();
        let waiter = tokio::spawn(async move {
            other
                .acquire(
                    "second",
                    &["b".into(), "a".into()],
                    &child,
                    Duration::from_secs(1),
                )
                .await
        });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        drop(first);
        let second = waiter.await.unwrap().unwrap();
        assert!(second.token() > first_token);
    }

    #[tokio::test]
    async fn cancellation_leaves_no_ownership_and_hierarchical_names_conflict() {
        let c = ResourceCoordinator::new();
        let cancel = CancellationToken::new();
        let held = c
            .acquire(
                "first",
                &["file:C:\\Work".into()],
                &cancel,
                Duration::from_secs(1),
            )
            .await
            .unwrap();
        let other = c.clone();
        let stop = cancel.child_token();
        let task_stop = stop.clone();
        let waiter = tokio::spawn(async move {
            other
                .acquire(
                    "second",
                    &["file:c:/work/child.txt".into()],
                    &task_stop,
                    Duration::from_secs(1),
                )
                .await
        });
        tokio::task::yield_now().await;
        stop.cancel();
        assert!(waiter.await.unwrap().is_err());
        assert_eq!(c.snapshot().len(), 1);
        drop(held);
    }

    #[tokio::test]
    async fn expiry_never_steals_live_ownership_and_drop_recovers() {
        let c = ResourceCoordinator::new();
        let cancel = CancellationToken::new();
        let mut held = c
            .acquire_with_lease(
                "first",
                &["desktop".into()],
                &cancel,
                Duration::from_secs(1),
                Duration::from_millis(5),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(held.check_valid().is_err());
        assert!(held.renew(Duration::from_secs(1)).is_err());
        assert!(c
            .acquire(
                "second",
                &["desktop".into()],
                &cancel,
                Duration::from_millis(5)
            )
            .await
            .is_err());
        drop(held);
        let mut next = c
            .acquire(
                "second",
                &["desktop".into()],
                &cancel,
                Duration::from_secs(1),
            )
            .await
            .unwrap();
        next.renew(Duration::from_secs(1)).unwrap();
        next.check_valid().unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_managers_never_overlap_exclusive_writers() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let c = ResourceCoordinator::new();
        let writers = Arc::new(AtomicUsize::new(0));
        let mut tasks = tokio::task::JoinSet::new();
        for id in 0..24 {
            let c = c.clone();
            let writers = writers.clone();
            tasks.spawn(async move {
                let cancel = CancellationToken::new();
                let _lease = c
                    .acquire(
                        &format!("manager-{id}"),
                        &["file:c:/shared/data".into()],
                        &cancel,
                        Duration::from_secs(2),
                    )
                    .await
                    .unwrap();
                assert_eq!(writers.fetch_add(1, Ordering::SeqCst), 0);
                tokio::task::yield_now().await;
                assert_eq!(writers.fetch_sub(1, Ordering::SeqCst), 1);
            });
        }
        while let Some(result) = tasks.join_next().await {
            result.unwrap();
        }
        assert!(c.snapshot().is_empty());
    }

    #[tokio::test]
    async fn panicked_worker_releases_guard_and_wildcard_excludes_other_domains() {
        let c = ResourceCoordinator::new();
        let other = c.clone();
        let failed = tokio::spawn(async move {
            let cancel = CancellationToken::new();
            let _lease = other
                .acquire(
                    "crashed",
                    &["desktop".into()],
                    &cancel,
                    Duration::from_secs(1),
                )
                .await
                .unwrap();
            panic!("simulated worker panic");
        });
        assert!(failed.await.is_err());
        assert!(c.snapshot().is_empty());
        let cancel = CancellationToken::new();
        let _global = c
            .acquire("global", &["*".into()], &cancel, Duration::from_secs(1))
            .await
            .unwrap();
        assert!(c
            .acquire(
                "other",
                &["different-domain".into()],
                &cancel,
                Duration::from_millis(5)
            )
            .await
            .is_err());
    }
}
