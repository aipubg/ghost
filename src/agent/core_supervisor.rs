//! Task progress events (a short in-memory history shown on the Tasks page) and
//! the ModelPool: every ready model endpoint with its live load, latency,
//! success rate and circuit-breaker cooldown, used when picking a model.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Mutex;

// ── Time helper ───────────────────────────────────────────────────────────────

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub static EVENT_BUS: once_cell::sync::Lazy<EventBus> =
    once_cell::sync::Lazy::new(|| EventBus::new(256));
pub static MODEL_POOL: once_cell::sync::Lazy<ModelPool> =
    once_cell::sync::Lazy::new(ModelPool::new);

// ── 1. Task progress events ───────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum TaskEventKind {
    TaskQueued,
    TaskStarted,
    ModelAssigned,
    ModelSwitched,
    StepCompleted,
    ProgressUpdated,
    UserInputRequired,
    VerificationStarted,
    TaskFailed,
    TaskCompleted,
    TaskCancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BusEvent {
    pub task_id: String,
    pub agent_id: String,
    pub ts_ms: i64,
    pub kind: TaskEventKind,
    pub state: String,
    pub progress: Option<f32>,
    pub detail: String,
    pub error: Option<String>,
    pub artifacts: Vec<String>,
}

/// The latest task events, oldest dropped first.
pub struct EventBus {
    ring: Mutex<VecDeque<BusEvent>>,
    ring_capacity: usize,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(512)
    }
}

impl EventBus {
    pub fn new(ring_capacity: usize) -> Self {
        let cap = ring_capacity.max(1);
        Self {
            ring: Mutex::new(VecDeque::with_capacity(cap)),
            ring_capacity: cap,
        }
    }

    pub fn publish(&self, mut event: BusEvent) {
        if event.ts_ms == 0 {
            event.ts_ms = now_ms();
        }
        let mut ring = self.ring.lock().unwrap_or_else(|p| p.into_inner());
        if ring.len() >= self.ring_capacity {
            ring.pop_front();
        }
        ring.push_back(event);
    }

    /// The last `limit` events, oldest first.
    pub fn recent(&self, limit: usize) -> Vec<BusEvent> {
        let ring = self.ring.lock().unwrap_or_else(|p| p.into_inner());
        let skip = ring.len().saturating_sub(limit);
        ring.iter().skip(skip).cloned().collect()
    }
}

// ── 2. ModelPool: load, latency and circuit breaker per endpoint ──────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolEndpoint {
    pub provider_id: String,
    pub model: String,
    pub base_url: String,
    pub local: bool,
    pub avg_latency_ms: f64,
    pub success_rate: f64,
    pub active_load: usize,
    pub max_concurrent: usize,
    pub consecutive_failures: u32,
    pub cooldown_until_ms: i64,
}

pub struct ModelPool {
    endpoints: Mutex<Vec<PoolEndpoint>>,
    failure_threshold: u32,
    base_cooldown_ms: i64,
}

impl Default for ModelPool {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelPool {
    pub fn new() -> Self {
        Self::with_circuit_breaker(3, 15_000)
    }

    pub fn with_circuit_breaker(failure_threshold: u32, base_cooldown_ms: i64) -> Self {
        Self {
            endpoints: Mutex::new(Vec::new()),
            failure_threshold: failure_threshold.max(1),
            base_cooldown_ms: base_cooldown_ms.max(1),
        }
    }

    pub fn register(&self, endpoint: PoolEndpoint) {
        let mut eps = self.endpoints.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = eps
            .iter_mut()
            .find(|e| e.provider_id == endpoint.provider_id && e.model == endpoint.model)
        {
            // Preserve live telemetry/cooldowns while refreshing static config metadata.
            existing.base_url = endpoint.base_url;
            existing.local = endpoint.local;
            if endpoint.max_concurrent > 0 {
                existing.max_concurrent = endpoint.max_concurrent;
            }
        } else {
            eps.push(endpoint);
        }
    }

    fn with_endpoint(&self, provider_id: &str, model: &str, f: impl FnOnce(&mut PoolEndpoint)) {
        let mut eps = self.endpoints.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(ep) = eps
            .iter_mut()
            .find(|e| e.provider_id == provider_id && (e.model == model || model.is_empty()))
        {
            f(ep);
        }
    }

    pub fn acquire_slot(&self, provider_id: &str, model: &str) {
        self.with_endpoint(provider_id, model, |ep| ep.active_load += 1);
    }

    pub fn release_slot(&self, provider_id: &str, model: &str) {
        self.with_endpoint(provider_id, model, |ep| {
            ep.active_load = ep.active_load.saturating_sub(1)
        });
    }

    pub fn record_latency_success(&self, provider_id: &str, model: &str, latency_ms: f64) {
        self.with_endpoint(provider_id, model, |ep| {
            ep.consecutive_failures = 0;
            ep.cooldown_until_ms = 0;
            ep.avg_latency_ms = if ep.avg_latency_ms <= 0.0 {
                latency_ms.max(0.0)
            } else {
                0.7 * ep.avg_latency_ms + 0.3 * latency_ms.max(0.0)
            };
            ep.success_rate = (0.85 * ep.success_rate + 0.15).clamp(0.0, 1.0);
        });
    }

    pub fn record_endpoint_failure(&self, provider_id: &str, model: &str) {
        let now = now_ms();
        let (threshold, base) = (self.failure_threshold, self.base_cooldown_ms);
        self.with_endpoint(provider_id, model, |ep| {
            ep.consecutive_failures = ep.consecutive_failures.saturating_add(1);
            ep.success_rate = (0.8 * ep.success_rate).clamp(0.0, 1.0);
            if ep.consecutive_failures >= threshold {
                let exp = (ep.consecutive_failures - threshold).min(5);
                ep.cooldown_until_ms = now + base.saturating_mul(1_i64 << exp).min(300_000);
            }
        });
    }

    pub fn snapshot(&self) -> Vec<PoolEndpoint> {
        self.endpoints
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(detail: &str) -> BusEvent {
        BusEvent {
            task_id: "t1".into(),
            agent_id: "core".into(),
            ts_ms: 0,
            kind: TaskEventKind::StepCompleted,
            state: "running".into(),
            progress: Some(0.5),
            detail: detail.into(),
            error: None,
            artifacts: vec![],
        }
    }

    #[test]
    fn events_keep_the_latest_in_order() {
        let bus = EventBus::new(3);
        for d in ["a", "b", "c", "d"] {
            bus.publish(event(d));
        }
        let recent: Vec<String> = bus.recent(10).into_iter().map(|e| e.detail).collect();
        assert_eq!(recent, ["b", "c", "d"], "the oldest was dropped");
        assert!(bus.recent(10).iter().all(|e| e.ts_ms > 0));
        let tail: Vec<String> = bus.recent(2).into_iter().map(|e| e.detail).collect();
        assert_eq!(tail, ["c", "d"]);
    }

    #[test]
    fn pool_tracks_load_latency_and_cooldown() {
        let pool = ModelPool::with_circuit_breaker(2, 60_000);
        let ep = |id: &str| PoolEndpoint {
            provider_id: id.into(),
            model: "m".into(),
            base_url: "https://example.invalid".into(),
            local: false,
            avg_latency_ms: 0.0,
            success_rate: 1.0,
            active_load: 0,
            max_concurrent: 4,
            consecutive_failures: 0,
            cooldown_until_ms: 0,
        };
        pool.register(ep("a"));
        pool.register(ep("a")); // registering again keeps one entry
        assert_eq!(pool.snapshot().len(), 1);

        pool.acquire_slot("a", "m");
        pool.acquire_slot("a", "");
        assert_eq!(pool.snapshot()[0].active_load, 2);
        pool.release_slot("a", "m");
        assert_eq!(pool.snapshot()[0].active_load, 1);

        pool.record_latency_success("a", "m", 400.0);
        pool.record_latency_success("a", "m", 200.0);
        assert!((pool.snapshot()[0].avg_latency_ms - 340.0).abs() < 1e-6);

        pool.record_endpoint_failure("a", "m");
        assert_eq!(
            pool.snapshot()[0].cooldown_until_ms,
            0,
            "one failure is not a breakdown"
        );
        pool.record_endpoint_failure("a", "m");
        assert!(
            pool.snapshot()[0].cooldown_until_ms > now_ms(),
            "two failures rest the endpoint"
        );
        pool.record_latency_success("a", "m", 100.0);
        assert_eq!(
            pool.snapshot()[0].cooldown_until_ms,
            0,
            "a success ends the rest"
        );
    }
}
