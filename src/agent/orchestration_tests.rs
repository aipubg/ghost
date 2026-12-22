//! Offline integration & acceptance tests covering the Universal Adaptive Multi-Agent
//! Orchestration & Execution Engine across all 15 acceptance criteria (§22).
//! Scripted replaces only the network provider boundary, exercising real scheduling,
//! locking, file versioning, bus communication, panic recovery, replanning, and persistence.

use super::*;
use crate::agent::{
    coordination::ManagerSpec,
    db::Db,
    failover,
    gateway::Gateway,
    orchestration_tools as scoped,
    provider::{self, Effort, Msg, Provider, Request, Response, Scripted},
    selftest::Recorder,
    tools, Shared,
};
use crate::config::Config;
use async_trait::async_trait;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};
use tokio_util::sync::CancellationToken;

struct Fixture {
    dir: PathBuf,
    shared: Arc<Shared>,
    provider: Arc<Scripted>,
    recorder: Arc<Recorder>,
}

impl Fixture {
    fn new(script: impl Fn(&Request<'_>, usize) -> Response + Send + Sync + 'static) -> Self {
        let dir =
            std::env::temp_dir().join(format!("ghost-orchestration-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let provider = Scripted::new(script);
        let shared = Shared::new(
            Db::in_memory().unwrap(),
            dir.clone(),
            Config::default(),
            Some(provider.clone()),
        );
        Self {
            dir,
            shared,
            provider,
            recorder: Arc::new(Recorder::default()),
        }
    }

    fn context(&self, objective: &str) -> RunCtx {
        RunCtx {
            shared: self.shared.clone(),
            provider: self.provider.clone(),
            cfg: Config::default(),
            sink: self.recorder.clone(),
            cancel: CancellationToken::new(),
            background: false,
            request: objective.into(),
            image: None,
            memory_ctx: String::new(),
            activated_skills: Mutex::new(HashSet::new()),
            usage: Mutex::new(Default::default()),
            trail: Mutex::new(Vec::new()),
            loop_guard: Mutex::new(Default::default()),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn test_job(id: &str, deps: &[&str]) -> Job {
    Job {
        id: id.into(),
        role: format!("test_worker_{id}"),
        task: format!("Calculate the value for {id}"),
        deps: deps.iter().map(|s| (*s).into()).collect(),
        resources: vec![],
        capability: "reasoning".into(),
        tools: "none".into(),
        priority: 0,
        completion_criteria: vec!["The sum 2 + 2 is independently checked as 4".into()],
        manager: Some("arithmetic".into()),
        ..Default::default()
    }
}

fn pass() -> Response {
    Scripted::text(
        r#"{"passed":true,"evidence":["Independent arithmetic check: 2 + 2 = 4"],"issues":[],"artifacts":[]}"#,
    )
}

fn reject() -> Response {
    Scripted::text(
        r#"{"passed":false,"evidence":[],"issues":["Expected 4 but received 5"],"artifacts":[]}"#,
    )
}

fn correction() -> Response {
    Scripted::text(
        r#"{"action":"retry","task":"Recalculate 2 + 2 and independently check each operand","capability":"reasoning","reason":"Previous output gave 5 instead of 4"}"#,
    )
}

fn identity(system: &str) -> &str {
    system
        .split("Your agent_id is `")
        .nth(1)
        .and_then(|s| s.split('`').next())
        .expect("specialized agent identity")
}

#[tokio::test]
async fn dynamic_plan_workers_and_independent_verifiers_complete_real_runtime() {
    let plan = serde_json::to_string(&Plan {
        jobs: vec![test_job("first", &[]), test_job("second", &["first"])],
        ..Default::default()
    })
    .unwrap();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("independent verification agent") {
            return pass();
        }
        if req.system.contains("test_worker_second") {
            assert!(
                provider::last_user_text(req).contains("first: 4"),
                "dependent gets verified parent output"
            );
        }
        Scripted::text("4")
    });
    let ctx = f.context("Calculate two linked arithmetic results");
    let outcome = execute(&ctx).await.unwrap();
    assert!(outcome.reached_end);
    assert!(outcome.answer.contains("first\n4"));
    assert!(outcome.answer.contains("second\n4"));
    let stored = store::load_run(&f.shared.db, &outcome.trace[0])
        .unwrap()
        .unwrap();
    assert_eq!(stored.status, "complete");
    let state: State = serde_json::from_str(&stored.plan_json).unwrap();
    assert!(state
        .nodes
        .values()
        .all(|n| n.status == "verified" && n.attempts == 1));
    let calls = f.provider.calls();
    let workers: HashSet<_> = calls
        .iter()
        .filter(|c| c.system.contains("test_worker_"))
        .map(|c| identity(&c.system))
        .collect();
    let verifiers: HashSet<_> = calls
        .iter()
        .filter(|c| c.system.contains("independent verification agent"))
        .map(|c| identity(&c.system))
        .collect();
    assert_eq!(workers.len(), 2);
    assert_eq!(verifiers.len(), 2);
    assert!(workers.is_disjoint(&verifiers));
    // Verify bus messages and agent execution records were persisted for observability.
    assert!(!store::list_run_events(&f.shared.db, &outcome.trace[0], 50)
        .unwrap()
        .is_empty());
    assert_eq!(
        store::list_agent_records(&f.shared.db, &outcome.trace[0])
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn rejected_result_corrects_only_affected_job_and_preserves_verified_sibling() {
    let counts = Arc::new([
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    ]);
    let seen = counts.clone();
    let plan = serde_json::to_string(&Plan {
        jobs: vec![
            test_job("bad", &[]),
            test_job("good", &[]),
            test_job("dependent", &["bad"]),
        ],
        ..Default::default()
    })
    .unwrap();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("corrective manager") {
            return correction();
        }
        if req.system.contains("independent verification agent") {
            return if provider::last_user_text(req).contains("Worker output:\n5") {
                reject()
            } else {
                pass()
            };
        }
        if req.system.contains("test_worker_bad") {
            return Scripted::text(if seen[0].fetch_add(1, Ordering::SeqCst) == 0 {
                "5"
            } else {
                "4"
            });
        }
        if req.system.contains("test_worker_good") {
            seen[1].fetch_add(1, Ordering::SeqCst);
        }
        if req.system.contains("test_worker_dependent") {
            seen[2].fetch_add(1, Ordering::SeqCst);
            let input = provider::last_user_text(req);
            assert!(input.contains("bad: 4"));
            assert!(!input.contains("bad: 5"));
        }
        Scripted::text("4")
    });
    let outcome = execute(&f.context("Calculate three related results"))
        .await
        .unwrap();
    assert!(outcome.reached_end);
    assert_eq!(counts[0].load(Ordering::SeqCst), 2);
    assert_eq!(counts[1].load(Ordering::SeqCst), 1);
    assert_eq!(counts[2].load(Ordering::SeqCst), 1);
    assert!(!outcome.answer.contains('5'));
}

#[tokio::test]
async fn permanent_rejection_is_bounded_and_never_executes_failed_dependency() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = attempts.clone();
    let corr_n = Arc::new(AtomicUsize::new(0));
    let cn = corr_n.clone();
    let plan = serde_json::to_string(&Plan {
        jobs: vec![test_job("bad", &[]), test_job("dependent", &["bad"])],
        ..Default::default()
    })
    .unwrap();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("corrective manager") {
            let k = cn.fetch_add(1, Ordering::SeqCst);
            return Scripted::text(&format!(
                r#"{{"action":"retry","task":"try alternative strategy {k}","capability":"reasoning","reason":"adjust attempt {k}"}}"#
            ));
        }
        if req.system.contains("independent verification agent") {
            return reject();
        }
        assert!(
            !req.system.contains("test_worker_dependent"),
            "failed dependency must block downstream execution"
        );
        count.fetch_add(1, Ordering::SeqCst);
        Scripted::text("5")
    });
    let outcome = execute(&f.context("Reject incorrect intermediate output"))
        .await
        .unwrap();
    assert!(!outcome.reached_end);
    assert_eq!(attempts.load(Ordering::SeqCst), MAX_ATTEMPTS as usize);
    let stored = store::load_run(&f.shared.db, &outcome.trace[0])
        .unwrap()
        .unwrap();
    assert_eq!(stored.status, "incomplete");
    let state: State = serde_json::from_str(&stored.plan_json).unwrap();
    assert_eq!(state.nodes["dependent"].attempts, 0);
    assert_eq!(state.nodes["dependent"].status, "blocked");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_objectives_have_distinct_run_agent_and_workspace_ids() {
    let planners = Arc::new(std::sync::Barrier::new(2));
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            planners.wait();
            return Scripted::text(
                &serde_json::to_string(&Plan {
                    jobs: vec![test_job("shared_name", &[])],
                    ..Default::default()
                })
                .unwrap(),
            );
        }
        if req.system.contains("independent verification agent") {
            return pass();
        }
        Scripted::text("4")
    });
    let a = f.context("First independent objective");
    let b = f.context("Second independent objective");
    let first = tokio::spawn(async move { execute(&a).await });
    let second = tokio::spawn(async move { execute(&b).await });
    let (a, b) = tokio::join!(first, second);
    let a = a.unwrap().unwrap();
    let b = b.unwrap().unwrap();
    assert!(a.reached_end && b.reached_end);
    assert_ne!(a.trace[0], b.trace[0]);
    let calls = f.provider.calls();
    let ids: Vec<_> = calls
        .iter()
        .filter(|c| c.system.contains("test_worker_shared_name"))
        .map(|c| identity(&c.system).to_owned())
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    let first_ws = crate::agent::profiles::workspace(&f.dir, &ids[0]);
    let second_ws = crate::agent::profiles::workspace(&f.dir, &ids[1]);
    assert_ne!(first_ws, second_ws);
    assert!(first_ws.is_dir() && second_ws.is_dir());
}

#[tokio::test]
async fn resume_interrupted_read_preserves_verified_work_without_replanning() {
    let f = Fixture::new(|req, _| {
        assert!(
            !req.system.contains("planning manager"),
            "resume must use durable plan"
        );
        assert!(
            !req.system.contains("test_worker_done"),
            "verified sibling must not repeat"
        );
        if req.system.contains("independent verification agent") {
            pass()
        } else {
            Scripted::text("4")
        }
    });
    let plan = Plan {
        jobs: vec![test_job("done", &[]), test_job("interrupted", &["done"])],
        ..Default::default()
    };
    let state = State {
        plan,
        nodes: BTreeMap::from([
            (
                "done".into(),
                NodeState {
                    status: "verified".into(),
                    attempts: 1,
                    output: "4".into(),
                    model: "scripted".into(),
                    error: String::new(),
                    verification: Some(Verification {
                        passed: true,
                        evidence: vec!["Previously independently computed 2 + 2 = 4".into()],
                        issues: vec![],
                        artifacts: vec![],
                        verifier_model: String::new(),
                    }),
                    ..Default::default()
                },
            ),
            (
                "interrupted".into(),
                NodeState {
                    status: "running".into(),
                    attempts: 1,
                    ..Default::default()
                },
            ),
        ]),
        managers: BTreeMap::new(),
        agents: Vec::new(),
        stage: "running".into(),
        replans: 0,
        answer: String::new(),
        max_parallel: default_parallel(),
        started_ms: 0,
        brief: Default::default(),
        dead_ends: Vec::new(),
    };
    store::create_run(
        &f.shared.db,
        "resume_read",
        "Recover interrupted arithmetic",
        &serde_json::to_string(&state).unwrap(),
    )
    .unwrap();
    let result = resume(&f.context("Recover interrupted arithmetic"), "resume_read")
        .await
        .unwrap();
    assert!(result.reached_end);
    let loaded = store::load_run(&f.shared.db, "resume_read")
        .unwrap()
        .unwrap();
    let state: State = serde_json::from_str(&loaded.plan_json).unwrap();
    assert_eq!(state.nodes["done"].attempts, 1);
    assert_eq!(state.nodes["interrupted"].attempts, 2);
}

#[tokio::test]
async fn interrupted_write_is_uncertain_and_never_blindly_replayed() {
    let f = Fixture::new(|_, _| {
        panic!("uncertain external effects must not call provider or repeat tools")
    });
    let mut write = test_job("write", &[]);
    write.tools = "all".into();
    let state = State {
        plan: Plan {
            jobs: vec![write],
            ..Default::default()
        },
        nodes: BTreeMap::from([(
            "write".into(),
            NodeState {
                status: "running".into(),
                attempts: 1,
                ..Default::default()
            },
        )]),
        managers: BTreeMap::new(),
        agents: Vec::new(),
        stage: "running".into(),
        replans: 0,
        answer: String::new(),
        max_parallel: default_parallel(),
        started_ms: 0,
        brief: Default::default(),
        dead_ends: Vec::new(),
    };
    store::create_run(
        &f.shared.db,
        "resume_write",
        "Recover interrupted action",
        &serde_json::to_string(&state).unwrap(),
    )
    .unwrap();
    let result = resume(&f.context("Recover interrupted action"), "resume_write")
        .await
        .unwrap();
    assert!(!result.reached_end);
    assert!(result.answer.contains("uncertain"));
    assert_eq!(f.provider.calls().len(), 0);
}

#[tokio::test]
async fn resumed_verified_artifact_is_rehashed_before_delivery() {
    let f = Fixture::new(|_, _| {
        panic!("changed verified artifact must fail before any provider execution")
    });
    let artifact = f.dir.join("answer.txt");
    std::fs::write(&artifact, "original result").unwrap();
    let digest = crate::agent::text::sha256_hex(b"original result");
    let state = State {
        plan: Plan {
            jobs: vec![test_job("done", &[])],
            ..Default::default()
        },
        nodes: BTreeMap::from([(
            "done".into(),
            NodeState {
                status: "verified".into(),
                attempts: 1,
                output: "original result".into(),
                verification: Some(Verification {
                    passed: true,
                    evidence: vec!["read original artifact".into()],
                    issues: vec![],
                    artifacts: vec![Artifact {
                        path: artifact.to_string_lossy().into_owned(),
                        sha256: digest,
                    }],
                    verifier_model: String::new(),
                }),
                ..Default::default()
            },
        )]),
        managers: BTreeMap::new(),
        agents: Vec::new(),
        stage: "running".into(),
        replans: 0,
        answer: String::new(),
        max_parallel: default_parallel(),
        started_ms: 0,
        brief: Default::default(),
        dead_ends: Vec::new(),
    };
    store::create_run(
        &f.shared.db,
        "tampered",
        "Deliver artifact",
        &serde_json::to_string(&state).unwrap(),
    )
    .unwrap();
    std::fs::write(&artifact, "tampered result").unwrap();
    let error = resume(&f.context("Deliver artifact"), "tampered")
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("integrity"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hierarchical_managers_and_submanagers_execute_concurrently_and_consolidate() {
    let mut j1 = test_job("sub_a1", &[]);
    j1.manager = Some("sub_alpha".into());
    let mut j2 = test_job("sub_a2", &[]);
    j2.manager = Some("sub_alpha".into());
    let mut j3 = test_job("sub_b1", &[]);
    j3.manager = Some("mgr_beta".into());
    let plan = Plan {
        managers: vec![
            ManagerSpec {
                id: "mgr_alpha".into(),
                role: "Alpha Manager".into(),
                parent_manager: None,
                objective: "Lead alpha stream".into(),
                completion_criteria: vec!["alpha verified".into()],
            },
            ManagerSpec {
                id: "sub_alpha".into(),
                role: "Alpha Sub-Manager".into(),
                parent_manager: Some("mgr_alpha".into()),
                objective: "Execute alpha jobs".into(),
                completion_criteria: vec!["sub_alpha verified".into()],
            },
            ManagerSpec {
                id: "mgr_beta".into(),
                role: "Beta Manager".into(),
                parent_manager: None,
                objective: "Lead beta stream".into(),
                completion_criteria: vec!["beta verified".into()],
            },
        ],
        jobs: vec![j1, j2, j3],
        ..Default::default()
    };
    let plan_json = serde_json::to_string(&plan).unwrap();
    let active_workers = Arc::new(AtomicUsize::new(0));
    let peak_workers = Arc::new(AtomicUsize::new(0));
    let aw = active_workers.clone();
    let pw = peak_workers.clone();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan_json);
        }
        if req.system.contains("independent verification agent") {
            return pass();
        }
        let cur = aw.fetch_add(1, Ordering::SeqCst) + 1;
        pw.fetch_max(cur, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(25));
        aw.fetch_sub(1, Ordering::SeqCst);
        Scripted::text("4")
    });
    let outcome = execute(&f.context("Run multi-manager hierarchical objective"))
        .await
        .unwrap();
    assert!(outcome.reached_end);
    assert!(
        peak_workers.load(Ordering::SeqCst) >= 2,
        "concurrent managers/workers must run in parallel"
    );
    let loaded = store::load_run(&f.shared.db, &outcome.trace[0])
        .unwrap()
        .unwrap();
    let st: State = serde_json::from_str(&loaded.plan_json).unwrap();
    assert_eq!(st.managers["sub_alpha"].status, "consolidated");
    assert_eq!(st.managers["sub_alpha"].verified_children, 2);
    assert_eq!(st.managers["mgr_beta"].verified_children, 1);
}

#[tokio::test]
async fn dynamic_dag_replanning_adapts_subgraph_and_blocks_identical_retry_loops() {
    let mut b = test_job("bad", &[]);
    b.tools = "none".into();
    let g = test_job("good", &[]);
    let d = test_job("dependent", &["bad"]);
    let initial_plan = serde_json::to_string(&Plan {
        jobs: vec![b, g, d],
        ..Default::default()
    })
    .unwrap();
    let replanned = Arc::new(AtomicUsize::new(0));
    let r_flag = replanned.clone();
    let good_count = Arc::new(AtomicUsize::new(0));
    let g_c = good_count.clone();

    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&initial_plan);
        }
        if req.system.contains("corrective manager") {
            r_flag.fetch_add(1, Ordering::SeqCst);
            return Scripted::text(
                r#"{"action":"replan_subgraph","reason":"Split failing node into prepare + execute","jobs":[{"id":"bad_prep","role":"test_worker_bad_prep","task":"Prepare operands","deps":[],"resources":[],"capability":"reasoning","tools":"none","priority":1,"completion_criteria":["operands ready"]},{"id":"bad_exec","role":"test_worker_bad_exec","task":"Compute 2+2 from operands","deps":["bad_prep"],"resources":[],"capability":"reasoning","tools":"none","priority":0,"completion_criteria":["result is 4"]}]}"#,
            );
        }
        if req.system.contains("independent verification agent") {
            return if provider::last_user_text(req).contains("Worker output:\nbad_attempt") {
                reject()
            } else {
                pass()
            };
        }
        if req.system.contains("test_worker_bad")
            && !req.system.contains("bad_prep")
            && !req.system.contains("bad_exec")
        {
            return Scripted::text("bad_attempt");
        }
        if req.system.contains("test_worker_good") {
            g_c.fetch_add(1, Ordering::SeqCst);
        }
        if req.system.contains("test_worker_dependent") {
            assert!(provider::last_user_text(req).contains("bad_exec: 4"));
        }
        Scripted::text("4")
    });

    let outcome = execute(&f.context("Adapt DAG dynamically when node fails"))
        .await
        .unwrap();
    assert!(outcome.reached_end);
    assert_eq!(replanned.load(Ordering::SeqCst), 1);
    assert_eq!(
        good_count.load(Ordering::SeqCst),
        1,
        "verified sibling must never re-run"
    );
    assert!(outcome.answer.contains("bad_prep\n4"));
    assert!(outcome.answer.contains("bad_exec\n4"));

    // Now test identical correction strategy loop detection.
    let loop_plan = serde_json::to_string(&Plan {
        jobs: vec![test_job("stuck", &[])],
        ..Default::default()
    })
    .unwrap();
    let corr_calls = Arc::new(AtomicUsize::new(0));
    let c_calls = corr_calls.clone();
    let f2 = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&loop_plan);
        }
        if req.system.contains("corrective manager") {
            c_calls.fetch_add(1, Ordering::SeqCst);
            return correction();
        }
        if req.system.contains("independent verification agent") {
            return reject();
        }
        Scripted::text("5")
    });
    let res = execute(&f2.context("Detect repeated identical strategy loop"))
        .await
        .unwrap();
    assert!(!res.reached_end);
    assert!(res.answer.contains("loop detected"));
    assert_eq!(corr_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_panic_releases_locks_and_replaces_underperforming_agent() {
    let mut risky = test_job("risky", &[]);
    risky.resources = vec!["file:c:/temp/shared_lock.txt".into()];
    let plan = serde_json::to_string(&Plan {
        jobs: vec![risky],
        ..Default::default()
    })
    .unwrap();
    let worker_calls = Arc::new(AtomicUsize::new(0));
    let wc = worker_calls.clone();

    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("corrective manager") {
            return correction();
        }
        if req.system.contains("independent verification agent") {
            return pass();
        }
        if wc.fetch_add(1, Ordering::SeqCst) == 0 {
            panic!("simulated worker panic inside spawned task");
        }
        Scripted::text("4")
    });

    let outcome = execute(&f.context("Recover cleanly from panicked worker"))
        .await
        .unwrap();
    assert!(outcome.reached_end, "{}", outcome.answer);
    assert_eq!(worker_calls.load(Ordering::SeqCst), 2);
    // Lock held by panicked worker must have been completely released via Drop.
    assert!(RESOURCE_COORDINATOR
        .snapshot()
        .iter()
        .all(|s| !s.resource.contains("shared_lock.txt")));
}

#[tokio::test]
async fn concurrent_file_modification_between_agents_is_detected() {
    let f = Fixture::new(|_, _| Scripted::text("ok"));
    let target = f.dir.join("concurrent.txt");
    std::fs::write(&target, "initial").unwrap();
    let ctx = f.context("Concurrent file conflict check");
    store::create_run(&f.shared.db, "r1", "Concurrent file conflict check", "{}").unwrap();

    let s1 = Arc::new(scoped::ExecutionScope {
        run_id: "r1".into(),
        agent_id: "agent_one".into(),
        workspace: f.dir.clone(),
        browser: Arc::new(crate::ghosttab::Hub::isolated()),
        browser_dir: f.dir.join("b1"),
        read_only: false,
    });
    let s2 = Arc::new(scoped::ExecutionScope {
        run_id: "r1".into(),
        agent_id: "agent_two".into(),
        workspace: f.dir.clone(),
        browser: Arc::new(crate::ghosttab::Hub::isolated()),
        browser_dir: f.dir.join("b2"),
        read_only: false,
    });
    let p_str = target.to_string_lossy().into_owned();
    scoped::scoped(s1.clone(), async {
        let r = tools::run(&ctx, "read_file", &json!({"path": p_str})).await;
        assert!(!r.is_error);
    })
    .await;
    scoped::scoped(s2.clone(), async {
        let r = tools::run(&ctx, "read_file", &json!({"path": p_str})).await;
        assert!(!r.is_error);
    })
    .await;
    scoped::scoped(s1, async {
        let w1 = tools::run(
            &ctx,
            "write_file",
            &json!({"path": p_str, "content": "by agent one"}),
        )
        .await;
        assert!(!w1.is_error, "{}", w1.text);
    })
    .await;
    scoped::scoped(s2, async {
        let w2 = tools::run(
            &ctx,
            "write_file",
            &json!({"path": p_str, "content": "stale overwrite"}),
        )
        .await;
        assert!(w2.is_error, "stale concurrent writer must be rejected");
        assert!(w2.text.contains("conflict"), "{}", w2.text);
    })
    .await;
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "by agent one");
}

#[tokio::test]
async fn model_pool_failover_and_diversity_routing_select_healthy_diverse_models() {
    struct FailRateLimit;
    #[async_trait]
    impl Provider for FailRateLimit {
        fn name(&self) -> &str {
            "primary"
        }
        async fn complete(&self, _req: &Request<'_>) -> Result<Response> {
            anyhow::bail!("HTTP 429 rate limit exceeded")
        }
    }
    let backup = Scripted::new(|_, _| Scripted::text("recovered answer"));
    let chain = failover::Failover::new(vec![
        failover::Entry {
            label: "primary-test-429".into(),
            provider_id: "primary".into(),
            key: 1,
            provider: Arc::new(FailRateLimit),
        },
        failover::Entry {
            label: "backup-test".into(),
            provider_id: "backup".into(),
            key: 1,
            provider: backup,
        },
    ]);
    let msgs = [Msg::user_text("hi")];
    let req = Request {
        system: "",
        messages: &msgs,
        tools: &[],
        max_tokens: 16,
        effort: Effort::Low,
        agent_model: false,
    };
    assert_eq!(
        chain.complete(&req).await.unwrap().text(),
        "recovered answer"
    );

    // Verify diversity & exclusion constraint avoids primary model when another model is configured.
    let dir = std::env::temp_dir().join(format!("ghost-div-route-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let gw_json = json!({
        "active": "ollama",
        "model": "qwen2.5:7b",
        "providers": [
            { "id": "ollama", "label": "Ollama", "kind": "openai", "base_url": "http://127.0.0.1:11434/v1", "needs_key": false, "model": "qwen2.5:7b", "models": ["qwen2.5:7b", "deepseek-r1:14b"] }
        ]
    });
    std::fs::write(
        dir.join("gateway.json"),
        serde_json::to_string_pretty(&gw_json).unwrap(),
    )
    .unwrap();
    let gw = Gateway::load(&dir).unwrap();
    let priors = HashMap::new();
    let (_, chosen, _) = gw
        .route_best_model_with_context(
            &dir,
            "reasoning",
            true,
            false,
            0,
            false,
            &["ollama:qwen2.5:7b".into()],
            &priors,
        )
        .unwrap();
    assert_eq!(
        chosen, "deepseek-r1:14b",
        "independent verifier/diversity router must pick alternative model"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn final_delivery_aggregates_verified_artifacts_and_preserves_strategy_knowledge() {
    let f = Fixture::new(|_, _| Scripted::text("placeholder"));
    let art = f.dir.join("deliverable.md");
    std::fs::write(&art, "# Report\nVerified content").unwrap();
    let art_path = art.to_string_lossy().into_owned();
    let digest = crate::agent::text::sha256_hex(b"# Report\nVerified content");
    let pass_with_art = json!({
        "passed": true,
        "evidence": ["Verified deliverable.md exists and matches SHA-256"],
        "issues": [],
        "artifacts": [{ "path": art_path, "sha256": digest }]
    })
    .to_string();
    let plan = serde_json::to_string(&Plan {
        jobs: vec![test_job("deliver", &[])],
        ..Default::default()
    })
    .unwrap();

    let f2 = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("independent verification agent") {
            return Scripted::text(&pass_with_art);
        }
        Scripted::text("Created verified deliverable")
    });
    let outcome = execute(&f2.context("Produce verified report deliverable"))
        .await
        .unwrap();
    assert!(outcome.reached_end);
    assert!(outcome.answer.contains("Verified Artifacts"));
    assert!(outcome.answer.contains(&digest[..12]));
    let hints =
        store::relevant_strategy_hints(&f2.shared.db, "Produce verified report deliverable", 3);
    assert!(hints.contains("PROVEN"));
}

fn one_job(extra: serde_json::Value) -> String {
    let mut job = json!({ "id": "solo", "role": "test_worker_solo", "task": "Work out the value of two plus two",
        "tools": "none", "completion_criteria": ["the sum is 4"], "expected_output": "a number" });
    for (k, v) in extra.as_object().unwrap() {
        job[k] = v.clone();
    }
    json!({ "jobs": [job] }).to_string()
}

#[tokio::test]
async fn sloppy_plan_in_prose_is_repaired_and_runs() {
    let f = Fixture::new(|req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text("<think>{\"jobs\": 1}</think>Sure, here is the plan:\n```json\n{\"tasks\":[{\"name\":\"First Part\",\"role\":\"test_worker_a\",\"description\":\"Work out the value of two plus two\",\"depends_on\":null},{\"id\":2,\"role\":\"test_worker_b\",\"task\":\"Double the value from the first part\",\"deps\":[\"First Part\",\"nobody\"],},]}\n```\nGood luck!");
        }
        if req.system.contains("independent verification agent") {
            return pass();
        }
        if req.system.contains("test_worker_b") {
            assert!(provider::last_user_text(req).contains("first_part: 4"));
        }
        Scripted::text("4")
    });
    let outcome = execute(&f.context("Calculate two linked values"))
        .await
        .unwrap();
    assert!(outcome.reached_end, "{}", outcome.answer);
    assert!(outcome.answer.contains("first_part\n4"));
}

#[tokio::test]
async fn failed_file_check_rejects_without_asking_a_model() {
    let plan = one_job(json!({ "checks": [{ "kind": "file_exists", "path": "never-made.txt" }] }));
    let verified = Arc::new(AtomicUsize::new(0));
    let v = verified.clone();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("independent verification agent") {
            v.fetch_add(1, Ordering::SeqCst);
            return pass();
        }
        if req.system.contains("corrective manager") {
            return correction();
        }
        Scripted::text("RESULT: I made the file\nNOT DONE: none")
    });
    let outcome = execute(&f.context("Make one small file")).await.unwrap();
    assert!(!outcome.reached_end);
    assert!(
        outcome.answer.contains("automatic checks failed"),
        "{}",
        outcome.answer
    );
    assert_eq!(verified.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn broken_verifier_never_reruns_the_worker() {
    let plan = one_job(json!({}));
    let (worked, judged) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (w, j) = (worked.clone(), judged.clone());
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("independent verification agent") {
            return match j.fetch_add(1, Ordering::SeqCst) {
                0 => Scripted::text("Looks fine to me!"),
                1 => Scripted::text(r#"{"passed":true,"evidence":["Looks good"],"issues":[]}"#),
                _ => pass(),
            };
        }
        w.fetch_add(1, Ordering::SeqCst);
        Scripted::text("4")
    });
    let outcome = execute(&f.context("Calculate one value")).await.unwrap();
    assert!(outcome.reached_end, "{}", outcome.answer);
    assert_eq!(
        (worked.load(Ordering::SeqCst), judged.load(Ordering::SeqCst)),
        (1, 3)
    );
}

#[tokio::test]
async fn a_verdict_with_unescaped_quotes_still_counts() {
    // Word for word the kind of reply that threw good work away on 30 November 2026.
    let verdict = "```json\n{\"passed\":true,\"evidence\":[\"snapshot shows e7 link \"Login\" under \"User account menu\"; no avatar\"],\"issues\":[],\"artifacts\":[]}\n```";
    let plan = one_job(json!({}));
    let worked = Arc::new(AtomicUsize::new(0));
    let w = worked.clone();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("independent verification agent") {
            return Scripted::text(verdict);
        }
        w.fetch_add(1, Ordering::SeqCst);
        Scripted::text("RESULT: not signed in")
    });
    let outcome = execute(&f.context("Calculate one value")).await.unwrap();
    assert!(outcome.reached_end, "{}", outcome.answer);
    assert_eq!(worked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn work_nobody_can_check_goes_on_but_nothing_final_rests_on_it() {
    let plan = json!({ "jobs": [
        { "id": "find", "role": "test_worker_find", "task": "List the three values with their names", "tools": "none", "completion_criteria": ["three values"], "expected_output": "a list" },
        { "id": "sum", "role": "test_worker_sum", "task": "Add the three values together", "deps": ["find"], "tools": "none", "completion_criteria": ["a sum"], "expected_output": "a sum" },
        { "id": "mail", "role": "test_worker_mail", "task": "Send the sum by email to the boss", "deps": ["sum"], "tools": "none", "completion_criteria": ["sent"], "expected_output": "a receipt" }
    ]}).to_string();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("independent verification agent") {
            return Scripted::text("It is probably fine.");
        }
        assert!(
            !req.system.contains("test_worker_mail"),
            "what cannot be taken back waits for checked work"
        );
        Scripted::text("RESULT: alpha, beta, gamma")
    });
    let outcome = execute(&f.context("List, add and mail three values"))
        .await
        .unwrap();
    assert!(!outcome.reached_end);
    assert!(
        outcome.answer.contains("nobody could check it"),
        "{}",
        outcome.answer
    );
    let stored = store::load_run(&f.shared.db, &outcome.trace[0])
        .unwrap()
        .unwrap();
    let state: State = serde_json::from_str(&stored.plan_json).unwrap();
    let status = |id: &str| state.nodes[id].status.as_str();
    assert_eq!(
        (status("find"), status("sum"), status("mail")),
        (UNCHECKED, UNCHECKED, "blocked")
    );
}

#[tokio::test]
async fn a_file_that_is_named_but_not_there_is_rejected_by_code() {
    let plan = one_job(json!({}));
    let judged = Arc::new(AtomicUsize::new(0));
    let j = judged.clone();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("independent verification agent") {
            j.fetch_add(1, Ordering::SeqCst);
            return pass();
        }
        if req.system.contains("corrective manager") {
            return correction();
        }
        Scripted::text("RESULT: 4\nFILES: C:\\never\\written\\here.md\nNOT DONE: none")
    });
    let outcome = execute(&f.context("Calculate one value")).await.unwrap();
    assert!(
        !outcome.reached_end && outcome.answer.contains("does not exist"),
        "{}",
        outcome.answer
    );
    assert_eq!(judged.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn waiting_for_the_user_stops_at_once() {
    let plan = one_job(json!({}));
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        assert!(
            req.system.contains("test_worker_solo"),
            "nothing to verify or correct"
        );
        Scripted::text("WAITING_FOR_USER\nKIND: sign_in\nNEED: साइट पर आपको लॉगिन करना होगा")
    });
    let outcome = execute(&f.context("Calculate one value")).await.unwrap();
    assert!(!outcome.reached_end);
    assert!(
        outcome
            .answer
            .contains("waiting for you — साइट पर आपको लॉगिन करना होगा"),
        "{}",
        outcome.answer
    );
    let stored = store::load_run(&f.shared.db, &outcome.trace[0])
        .unwrap()
        .unwrap();
    let state: State = serde_json::from_str(&stored.plan_json).unwrap();
    assert_eq!(
        (
            state.nodes["solo"].status.as_str(),
            state.nodes["solo"].waiting_kind.as_str()
        ),
        ("waiting_for_user", "sign_in")
    );
}

#[tokio::test]
async fn cut_off_reply_is_continued_not_lost() {
    let plan = one_job(json!({}));
    let turns = Arc::new(AtomicUsize::new(0));
    let n = turns.clone();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("independent verification agent") {
            return pass();
        }
        if n.fetch_add(1, Ordering::SeqCst) == 0 {
            return Response {
                stop: provider::Stop::MaxTokens,
                ..Scripted::text("first half, ")
            };
        }
        Scripted::text("second half")
    });
    let outcome = execute(&f.context("Calculate one value")).await.unwrap();
    assert!(outcome.reached_end, "{}", outcome.answer);
    assert!(
        outcome.answer.contains("first half, second half"),
        "{}",
        outcome.answer
    );
}

#[tokio::test]
async fn announcing_work_is_sent_back_to_do_it() {
    let plan = one_job(json!({ "tools": "read" }));
    let turns = Arc::new(AtomicUsize::new(0));
    let n = turns.clone();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("independent verification agent") {
            return pass();
        }
        assert!(
            !req.system.contains("spawn_agents"),
            "workers are not told to delegate"
        );
        Scripted::text(if n.fetch_add(1, Ordering::SeqCst) == 0 {
            "I will look into it now."
        } else {
            "RESULT: 4\nEVIDENCE: 2 + 2\nNOT DONE: none"
        })
    });
    let outcome = execute(&f.context("Calculate one value")).await.unwrap();
    assert!(outcome.reached_end, "{}", outcome.answer);
    assert_eq!(turns.load(Ordering::SeqCst), 2);
    assert!(
        outcome.answer.contains("solo\n4") && !outcome.answer.contains("EVIDENCE"),
        "{}",
        outcome.answer
    );
}

#[tokio::test]
async fn unsound_plan_is_revised_before_work_starts() {
    let f = Fixture::new(|req, _| {
        if req.system.contains("review another planner's plan") {
            return Scripted::text(&json!({ "verdict": "revise", "problems": ["missing part"],
                "plan": serde_json::from_str::<serde_json::Value>(&one_job(json!({ "id": "revised" }))).unwrap() }).to_string());
        }
        if req.system.contains("understand the objective") {
            return Scripted::text(r#"{"goal":"Know the sum","deliverables":["the sum"]}"#);
        }
        if req.system.contains("planning manager") {
            assert!(provider::last_user_text(req).contains("Goal: Know the sum"));
            return Scripted::text(&one_job(json!({})));
        }
        if req.system.contains("independent verification agent") {
            return pass();
        }
        assert!(
            provider::last_user_text(req).contains("Goal: Know the sum"),
            "workers know the goal they serve"
        );
        Scripted::text("4")
    });
    let outcome = execute(&f.context("Research the full sum")).await.unwrap();
    assert!(
        outcome.reached_end && outcome.answer.contains("revised\n4"),
        "{}",
        outcome.answer
    );
}

#[tokio::test]
async fn a_question_is_pinned_and_the_answer_continues_the_same_run() {
    let plan = json!({ "jobs": [
        { "id": "code", "role": "test_worker_code", "task": "Enter the one-time code on the page", "tools": "none", "completion_criteria": ["the page accepts it"], "expected_output": "a confirmation" },
        { "id": "after", "role": "test_worker_after", "task": "List what the page shows afterwards", "deps": ["code"], "tools": "none", "completion_criteria": ["a list"], "expected_output": "a list" }
    ]}).to_string();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("independent verification agent") {
            return pass();
        }
        if req.system.contains("test_worker_code")
            && !provider::last_user_text(req).contains("778899")
        {
            return Scripted::text(
                "WAITING_FOR_USER\nKIND: code\nNEED: the site sent a one-time code, I need it",
            );
        }
        Scripted::text("accepted")
    });
    let db = &f.shared.db;
    board::open(db, "t1", "Enter the code", "Enter the code").unwrap();
    let ctx = f.context("Enter the code on the page");
    let first = board::scope("t1".into(), execute(&ctx)).await.unwrap();
    assert!(!first.reached_end);
    let card = board::get(db, "t1").unwrap();
    assert_eq!(card.status, "needs_user");
    assert!(card.question.contains("one-time code"), "{}", card.question);
    let progress = progress_text(db, &card.run_id);
    assert!(
        progress.contains("0 of 2") && progress.contains("waiting for the user"),
        "{progress}"
    );
    board::restart(db, "t1").unwrap();
    let second = board::scope(
        "t1".into(),
        continue_run(&ctx, &card.run_id, "the code is 778899"),
    )
    .await
    .unwrap();
    assert!(second.reached_end, "{}", second.answer);
    assert_eq!(board::get(db, "t1").unwrap().status, "done");
    assert!(
        progress_text(db, &card.run_id).contains("2 of 2"),
        "the part that depended on it ran too"
    );
}

#[test]
fn an_answer_opens_the_waiting_job_the_way_it_was_meant() {
    let make = |kind: &str| {
        let (mut plan, _, _) = plan_from(
            json!({ "jobs": [{ "id": "a", "task": "Read the page and send the summary" }] }),
            &HashSet::new(),
        )
        .unwrap();
        plan.jobs[0].session.clear();
        let node = NodeState {
            status: WAITING.into(),
            error: "may I send it?".into(),
            waiting_kind: kind.into(),
            ..Default::default()
        };
        State {
            plan,
            nodes: BTreeMap::from([("a".to_owned(), node)]),
            managers: BTreeMap::new(),
            agents: Vec::new(),
            stage: "running".into(),
            replans: 0,
            answer: String::new(),
            max_parallel: 1,
            started_ms: 0,
            brief: Default::default(),
            dead_ends: Vec::new(),
        }
    };
    let mut s = make("permission");
    assert_eq!(
        reopen(
            &mut s,
            &format!("{} just keep the draft", handover::REFUSED)
        ),
        1
    );
    assert!(
        s.plan.jobs[0].task.contains("just keep the draft")
            && s.plan.jobs[0].task.contains("do not ask for it again")
    );
    assert_eq!(
        (
            s.nodes["a"].status.as_str(),
            s.plan.jobs[0].session.as_str()
        ),
        ("pending", "")
    );
    // Signed in where the user can see it, not in a browser of the worker's own.
    let mut s = make("sign_in");
    reopen(&mut s, "done, I am signed in");
    assert_eq!(s.plan.jobs[0].session, "signed_in");
    let mut s = make("sign_in");
    reopen(&mut s, handover::REFUSED);
    assert_eq!(s.plan.jobs[0].session, "");
}

#[test]
fn signing_in_is_dropped_from_a_plan_the_user_did_not_allow_it_for() {
    let make = || {
        plan_from(
            json!({ "jobs": [{ "id": "a", "task": "Log in and list the invitations" }] }),
            &HashSet::new(),
        )
        .unwrap()
        .0
    };
    let hand = |granted: &str| {
        handover::Handover {
            instruction: "x".into(),
            granted: vec![granted.into()],
            ..Default::default()
        }
        .brief()
    };
    let mut p = make();
    assert_eq!(p.jobs[0].session, "signed_in");
    respect_limits(&hand("sign_in"), &mut p);
    respect_limits("typed in chat", &mut p);
    assert_eq!(p.jobs[0].session, "signed_in");
    respect_limits(&hand("install"), &mut p);
    assert_eq!(p.jobs[0].session, "");
}

#[tokio::test]
async fn asking_in_hindi_without_a_kind_reaches_the_user_instead_of_looping() {
    let plan = one_job(json!({}));
    let worked = Arc::new(AtomicUsize::new(0));
    let w = worked.clone();
    let f = Fixture::new(move |req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&plan);
        }
        if req.system.contains("corrective manager") {
            return correction();
        }
        assert!(
            req.system.contains("test_worker_solo"),
            "there is nothing to verify"
        );
        w.fetch_add(1, Ordering::SeqCst);
        Scripted::text("BLOCKED: आपकी अनुमति चाहिए")
    });
    let outcome = execute(&f.context("Calculate one value")).await.unwrap();
    assert!(
        outcome
            .answer
            .contains("waiting for you — आपकी अनुमति चाहिए"),
        "{}",
        outcome.answer
    );
    assert!(
        worked.load(Ordering::SeqCst) < MAX_ATTEMPTS as usize * 3,
        "asked again, then asked the user"
    );
}

fn finished(outputs: &[(&str, &str)]) -> State {
    let plan = Plan {
        jobs: outputs.iter().map(|(id, _)| test_job(id, &[])).collect(),
        ..Default::default()
    };
    let nodes = outputs
        .iter()
        .map(|(id, out)| {
            (
                (*id).to_owned(),
                NodeState {
                    status: "verified".into(),
                    output: (*out).to_owned(),
                    ..Default::default()
                },
            )
        })
        .collect();
    State {
        plan,
        nodes,
        managers: BTreeMap::new(),
        agents: Vec::new(),
        stage: "complete".into(),
        replans: 0,
        answer: String::new(),
        max_parallel: 1,
        started_ms: 0,
        brief: Default::default(),
        dead_ends: Vec::new(),
    }
}

#[tokio::test]
async fn one_changed_digit_never_reaches_the_user() {
    let state = finished(&[
        (
            "a",
            "RESULT: 12 checks ran, 8 checks passed, 4 checks failed",
        ),
        ("b", "RESULT: the log is C:\\out\\run.log"),
    ]);
    let seen = Arc::new(AtomicUsize::new(0));
    let s = seen.clone();
    let f = Fixture::new(move |req, _| {
        assert!(req.system.contains("You write Ghost's final answer"));
        let n = s.fetch_add(1, Ordering::SeqCst);
        if n > 0 {
            assert!(provider::last_user_text(req).contains("did not match the material"));
        }
        Scripted::text(if n == 0 {
            "7 checks failed. Log: C:\\out\\run.log"
        } else {
            "4 checks failed. Log: C:\\out\\run.log"
        })
    });
    let ctx = f.context("run 7 checks");
    assert_eq!(
        write_answer(&ctx, "r", &state, "").await.unwrap(),
        "4 checks failed. Log: C:\\out\\run.log"
    );
    assert_eq!(
        seen.load(Ordering::SeqCst),
        2,
        "the wrong one was sent back"
    );
    // A writer that keeps getting it wrong is not used at all.
    let g = Fixture::new(|_, _| Scripted::text("8 checks failed"));
    assert!(write_answer(&g.context("x"), "r", &state, "")
        .await
        .is_none());
    let plain = plain_answer(&state, "").unwrap();
    assert!(
        plain.contains("4 checks failed")
            && plain.contains("run.log")
            && !plain.contains("test_worker"),
        "{plain}"
    );
}

/// Every place in the database that contains `marker`.
fn found_in(db: &Db, marker: &str) -> Vec<String> {
    db.with(|c| {
        let tables: Vec<String> = {
            let mut st = c.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
            let rows = st.query_map([], |r| r.get(0))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let mut hits = Vec::new();
        for t in tables {
            let cols: Vec<String> = {
                let mut st = c.prepare(&format!("PRAGMA table_info(\"{t}\")"))?;
                let rows = st.query_map([], |r| r.get(1))?;
                rows.filter_map(|r| r.ok()).collect()
            };
            for col in cols {
                let n: i64 = c
                    .query_row(&format!("SELECT COUNT(*) FROM \"{t}\" WHERE instr(lower(CAST(\"{col}\" AS TEXT)), ?1) > 0"), [marker], |r| r.get(0))
                    .unwrap_or(0);
                if n > 0 {
                    hits.push(format!("{t}.{col}"));
                }
            }
        }
        Ok(hits)
    })
    .unwrap()
}

#[tokio::test]
async fn private_mode_leaves_nothing_of_a_conversation_behind() {
    use crate::agent::{run_turn, save_live_turn, TurnOptions};
    let f = Fixture::new(|req, _| {
        if req.system.contains("planning manager") {
            return Scripted::text(&one_job(json!({})));
        }
        if req.system.contains("independent verification agent") {
            return pass();
        }
        Scripted::text("quokkaword it is")
    });
    let db = &f.shared.db;
    let say = |save: bool, text: &'static str, workflow: Option<&str>| {
        let cfg = Config {
            save_chats: save,
            ..Config::default()
        };
        let opts = TurnOptions {
            workflow: workflow.map(str::to_owned),
            ..TurnOptions::default()
        };
        run_turn(
            f.shared.clone(),
            f.provider.clone(),
            f.recorder.clone(),
            cfg,
            text,
            opts,
            CancellationToken::new(),
        )
    };
    // Small talk, one assistant, and the whole orchestrator.
    say(false, "what is zebraword?", None).await.unwrap();
    say(false, "tell me about zebraword", Some("quick"))
        .await
        .unwrap();
    say(false, "Calculate the zebraword value for me now", None)
        .await
        .unwrap();
    save_live_turn(db, false, "I prefer zebraword always", "quokkaword noted");
    assert_eq!(
        (found_in(db, "zebraword"), found_in(db, "quokkaword")),
        (vec![], vec![])
    );
    // With saving on it is all there.
    save_live_turn(db, true, "I prefer zebraword always", "quokkaword noted");
    say(true, "tell me about zebraword", Some("quick"))
        .await
        .unwrap();
    assert!(
        found_in(db, "zebraword")
            .iter()
            .any(|h| h == "turns.request")
            && found_in(db, "quokkaword")
                .iter()
                .any(|h| h == "turns.answer")
    );
}
