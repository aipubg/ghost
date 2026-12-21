//! Always-on background worker (GhostDots Runner DNA).
//!
//! Every second it claims at most one due task. While a task runs, its lease is
//! checked every 100 ms; if the lease is lost (expired, cancelled) the run is
//! aborted. Agent tasks have a 10 minute limit, page watches 60 seconds.

use anyhow::{bail, Result};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use super::choice::Panel;
use super::tasks::{self, Claim, Monitor};
use super::text::{preview, unix_ms};
use super::{run_turn, Shared, Sink, TurnOptions};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutopilotState {
    pub objective: String,
    pub iteration: u32,
    pub max_iterations: u32,
    pub best_progress: u32,
    pub stalls: u32,
    #[serde(default)]
    pub log: Vec<String>,
}

const TICK: Duration = Duration::from_secs(1);
/// Scheduled tasks run as one assistant with its own checkpoints, not through the
/// orchestrator, so this is their real limit.
const AGENT_TIMEOUT: Duration = Duration::from_secs(60 * 60);
const MONITOR_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_CONCURRENT_TASKS: usize = 3;

/// Background runs only surface what needs the user: choices and notices.
struct BackgroundSink(Arc<dyn Sink>);

impl Sink for BackgroundSink {
    fn artifact(&self, a: &serde_json::Value) {
        self.0.artifact(a);
    }
    fn line(&self, line: &str) {
        if line.starts_with("▸ Waiting for your") {
            self.0.line(&format!("{line} (background task)"));
        }
    }
    fn choice(&self, p: &Panel) {
        let mut p = p.clone();
        p.background = true;
        self.0.choice(&p)
    }
    fn ask_over(&self, id: &str) {
        self.0.ask_over(id)
    }
    fn notify(&self, title: &str, body: &str) {
        self.0.notify(title, body)
    }
    fn takeover(&self, s: &serde_json::Value) {
        self.0.takeover(s)
    }
}

pub async fn run_forever_with_cancel(
    shared: Arc<Shared>,
    sink: Arc<dyn Sink>,
    shutdown: CancellationToken,
) {
    tracing::info!("background runner started");
    match tasks::recover_orphaned(&shared.db, unix_ms()) {
        Ok(n) if n > 0 => tracing::info!("recovered {n} orphaned background task(s) on startup"),
        Err(e) => tracing::warn!("orphaned task recovery failed: {e}"),
        _ => {}
    }
    let mut ticks: u64 = 0;
    // Allow up to MAX_CONCURRENT_TASKS background tasks concurrently so fast
    // monitors, scheduled posts, and feeds are not blocked by long agent jobs.
    let mut active = tokio::task::JoinSet::new();
    let mut learning_workers = tokio::task::JoinSet::new();
    let mut learning_cancel = CancellationToken::new();
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => {
                tracing::info!("background runner shutting down");
                active.abort_all();
                learning_cancel.cancel();
                learning_workers.abort_all();
                while active.join_next().await.is_some() {}
                let _ = tasks::interrupt_all_running(&shared.db);
                break;
            }
            _ = tokio::time::sleep(TICK) => {}
        }
        while let Some(result) = active.try_join_next() {
            if let Err(e) = result {
                tracing::warn!("background worker stopped: {e}");
            }
        }
        while let Some(result) = learning_workers.try_join_next() {
            if let Err(e) = result {
                tracing::warn!("idle learning worker stopped: {e}");
            }
        }
        // Work handed over by voice counts too: idle research must not compete with it for the models.
        let foreground = shared
            .foreground_runs
            .load(std::sync::atomic::Ordering::SeqCst)
            > 0
            || shared
                .active_bg_tasks
                .load(std::sync::atomic::Ordering::SeqCst)
                > 0
            || super::operators::has_running();
        if foreground
            || !active.is_empty()
            || shared.cfg().paused
            || !super::learning::settings(&shared.db)
                .map(|s| s.enabled)
                .unwrap_or(false)
        {
            learning_cancel.cancel();
        }
        if shared.cfg().paused {
            continue;
        }
        // Operators are checked every 20 seconds (their schedules are per minute at most).
        ticks += 1;
        if ticks % 20 == 0 {
            super::operators::start_due(&shared, &sink);
        }
        // Hourly sleep/dream consolidation sweep: prune expired ephemeral memories & refresh MEMORY.md.
        if ticks % 3600 == 0 {
            let _ = super::ghost_recall::ghost_recall_policy_prune(
                &shared.db,
                None,
                &std::collections::HashMap::new(),
                false,
            );
            let vault = shared.cfg().memory_vault_dir();
            let _ = super::memory::export_markdown_snapshot(&shared.db, &vault);
        }
        if let Err(e) = fire_cron(&shared) {
            tracing::warn!("cron check failed; retrying next tick: {e}");
        }
        if ticks % 5 == 0 {
            let s = shared.clone();
            tokio::task::spawn_blocking(move || super::inbound::housekeeping(&s));
        }
        while active.len() < MAX_CONCURRENT_TASKS {
            let claim = match tasks::claim(&shared.db, unix_ms(), tasks::DEFAULT_LEASE_MS) {
                Ok(Some(c)) => c,
                Ok(None) => break,
                Err(e) => {
                    tracing::warn!("background claim failed: {e}");
                    break;
                }
            };
            let shared = shared.clone();
            learning_cancel.cancel();
            let sink = sink.clone();
            let stop = shutdown.child_token();
            active.spawn(async move {
                if let Err(e) = run_claimed(&shared, &sink, claim, stop).await {
                    tracing::warn!("background task failed: {e}");
                }
            });
        }
        if ticks % 15 == 0 && active.is_empty() && !foreground && learning_workers.is_empty() {
            learning_cancel = shutdown.child_token();
            let cancel = learning_cancel.clone();
            let shared = shared.clone();
            learning_workers.spawn(async move {
                if let Err(e) = super::learning::cycle(shared, cancel).await {
                    tracing::debug!("idle research deferred: {e:#}");
                }
            });
        }
    }
}

/// Queue an agent task for every cron job due this minute.
pub fn fire_cron(shared: &Arc<Shared>) -> Result<usize> {
    Ok(super::ghost_claw::cron_enqueue_due(&shared.db, unix_ms())?.len())
}

/// Claim and run at most one due task. Returns whether a task ran.
pub async fn tick(shared: &Arc<Shared>, sink: &Arc<dyn Sink>) -> Result<bool> {
    let Some(claim) = tasks::claim(&shared.db, unix_ms(), tasks::DEFAULT_LEASE_MS)? else {
        return Ok(false);
    };
    run_claimed(shared, sink, claim, CancellationToken::new()).await?;
    Ok(true)
}

async fn run_claimed(
    shared: &Arc<Shared>,
    sink: &Arc<dyn Sink>,
    claim: Claim,
    cancel: CancellationToken,
) -> Result<()> {
    let run = super::runs::start(
        Some(shared),
        super::runs::Start {
            kind: if claim.task.kind == "agent" {
                "task"
            } else {
                claim.task.kind.as_str()
            },
            title: &claim.task.title,
            parent: None,
            parent_token: Some(&cancel),
            deadline: None,
        },
    );
    let cancel = run.token.clone();
    let _cancel_on_drop = scopeguard::guard(cancel.clone(), |token| token.cancel());
    let watchdog = {
        let shared = shared.clone();
        let claim = claim.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let mut polls: u64 = 0;
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if cancel.is_cancelled() {
                    break;
                }
                if !tasks::owns(&shared.db, &claim).unwrap_or(false) {
                    cancel.cancel();
                    break;
                }
                // Heartbeat lease renewal every 60 seconds while running.
                polls += 1;
                if polls % 600 == 0 {
                    if !tasks::renew_lease(&shared.db, &claim, tasks::DEFAULT_LEASE_MS)
                        .unwrap_or(false)
                    {
                        cancel.cancel();
                        break;
                    }
                }
            }
        })
    };
    let limit = if claim.task.kind == "monitor" {
        MONITOR_TIMEOUT
    } else {
        AGENT_TIMEOUT
    };
    let outcome =
        tokio::time::timeout(limit, run_claim(shared, sink, &claim, cancel.clone())).await;
    // Stopped from the Tasks page (or shutdown) before it finished on its own.
    let stopped = cancel.is_cancelled();
    cancel.cancel();
    let _ = watchdog.await;
    match outcome {
        Ok(Ok(())) => {
            // The history says what the task itself says, not just that the code returned.
            let (status, detail) = final_status(shared, &claim);
            run.finish(status, &detail);
            ask_after_giving_up(shared, sink, &claim);
        }
        Ok(Err(e)) if stopped => {
            let msg = format!("{e:#}");
            run.finish("cancelled", &msg);
            tasks::interrupt(&shared.db, &claim, &msg)?;
        }
        Ok(Err(e)) => {
            let msg = format!("{e:#}");
            run.finish("failed", &msg);
            tasks::fail(&shared.db, &claim, &msg)?;
            if !ask_after_giving_up(shared, sink, &claim) {
                super::outbox::say(
                    &shared.db,
                    sink.as_ref(),
                    "task",
                    &format!("Background task \"{}\" failed", claim.task.title),
                    &preview(&msg, 220),
                );
            }
        }
        Err(_) => {
            let msg = format!(
                "Exceeded the {} second limit. Review completed effects before retrying.",
                limit.as_secs()
            );
            run.finish("timed_out", &msg);
            tasks::time_out(&shared.db, &claim, &msg)?;
            if !ask_after_giving_up(shared, sink, &claim) {
                super::outbox::say(
                    &shared.db,
                    sink.as_ref(),
                    "task",
                    &format!("Background task \"{}\" timed out", claim.task.title),
                    &msg,
                );
            }
        }
    }
    Ok(())
}

/// How the task really ended, for the run history.
fn final_status(shared: &Arc<Shared>, claim: &Claim) -> (&'static str, String) {
    let Ok(Some(t)) = tasks::get(&shared.db, &claim.task.id) else {
        return ("interrupted", String::new());
    };
    if let Some(q) = super::questions::pending_for(&shared.db, &t.id) {
        return ("waiting_for_user", q);
    }
    let detail = t.error.clone().unwrap_or_default();
    match t.status.as_str() {
        "completed" => ("completed", String::new()),
        "blocked" => (
            "blocked",
            if detail.is_empty() {
                t.result.unwrap_or_default()
            } else {
                detail
            },
        ),
        "failed" => ("failed", detail),
        "cancelled" => ("cancelled", detail),
        _ => ("interrupted", detail),
    }
}

/// A recurring task that stopped after too many failures becomes a question, which
/// is the one way the user can start it again. Returns whether it was asked.
fn ask_after_giving_up(shared: &Arc<Shared>, sink: &Arc<dyn Sink>, claim: &Claim) -> bool {
    let Ok(Some(t)) = tasks::get(&shared.db, &claim.task.id) else {
        return false;
    };
    if t.status != "blocked"
        || t.failures < tasks::MAX_FAILURES
        || super::questions::pending_for(&shared.db, &t.id).is_some()
    {
        return false;
    }
    let error = t.error.unwrap_or_default();
    let question = format!(
        "{} Answer to try again (add anything that helps), or cancel the task.",
        preview(&error, 400)
    );
    if let Err(e) = super::questions::park(&shared.db, &t.id, &question) {
        tracing::warn!("question not saved: {e:#}");
        return false;
    }
    super::outbox::say(
        &shared.db,
        sink.as_ref(),
        "question",
        &format!("\"{}\" stopped and needs you", t.title),
        &preview(&question, 300),
    );
    true
}

/// Park a task until the user answers.
fn park_for_answer(
    shared: &Arc<Shared>,
    sink: &Arc<dyn Sink>,
    claim: &Claim,
    q: &str,
) -> Result<()> {
    if super::questions::block_task(&shared.db, &claim.task.id, &claim.lease, q)? {
        super::outbox::notify(
            &shared.db,
            sink.as_ref(),
            "question",
            &format!("\"{}\" needs your answer", claim.task.title),
            &format!(
                "{}\nAnswer it on the Tasks page; the task continues from where it stopped.",
                preview(q, 300)
            ),
            Some(
                format!(
                    "question:{}:{}",
                    claim.task.id,
                    super::text::sha256_hex(q.as_bytes())
                )
                .as_str(),
            ),
        );
    }
    Ok(())
}

fn ensure_active(db: &super::db::Db, claim: &Claim, cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() || !tasks::owns(db, claim).unwrap_or(false) {
        bail!("Task cancelled or claim ownership lost");
    }
    Ok(())
}

async fn run_claim(
    shared: &Arc<Shared>,
    sink: &Arc<dyn Sink>,
    claim: &Claim,
    cancel: CancellationToken,
) -> Result<()> {
    ensure_active(&shared.db, claim, &cancel)?;

    if claim.task.kind == "monitor" {
        let mut monitor: Monitor = serde_json::from_str(&claim.task.state)?;
        let (_, text) = tokio::select! {
            _ = cancel.cancelled() => bail!("Monitor task cancelled"),
            r = super::tools::fetch_text(&monitor.url) => r?,
        };
        ensure_active(&shared.db, claim, &cancel)?;
        let check = tasks::evaluate(&mut monitor, &text);
        let state_json = serde_json::to_string(&monitor)?;
        let title = format!("Watch \"{}\"", claim.task.title);
        // The alert is saved with the new monitor state in one transaction, then shown.
        // A retry from the old state produces the same key, so it never alerts twice.
        let dedup = format!(
            "monitor:{}:{}",
            claim.task.id,
            super::text::sha256_hex(state_json.as_bytes())
        );
        tasks::finish_and(&shared.db, claim, &check.summary, Some(&state_json), |c| {
            if check.notify {
                super::outbox::enqueue_in(c, "monitor", &title, &check.summary, Some(&dedup))?;
            }
            Ok(())
        })?;
        super::outbox::deliver(&shared.db, sink.as_ref());
        return Ok(());
    }

    if claim.task.kind == "reminder" {
        // Nothing to think about: the words, at the time.
        let late = claim
            .task
            .next_run_at
            .map(|t| unix_ms() - t)
            .filter(|ms| *ms > 5 * 60_000);
        let words = match claim
            .task
            .next_run_at
            .filter(|_| late.is_some())
            .and_then(chrono::DateTime::from_timestamp_millis)
        {
            Some(t) => format!(
                "{} (this was for {})",
                claim.task.prompt,
                t.with_timezone(&chrono::Local).format("%a %d %b, %H:%M")
            ),
            None => claim.task.prompt.clone(),
        };
        tasks::finish(&shared.db, claim, &words, None)?;
        super::outbox::say(&shared.db, sink.as_ref(), "reminder", "Reminder", &words);
        return Ok(());
    }

    if claim.task.kind == "post" {
        let job: super::social::PostJob = serde_json::from_str(&claim.task.state)?;
        let clean = super::social::validate_targets(&job.text, &job.platforms)?;
        let mut results = Vec::new();
        let mut attempted = Vec::new();
        let mut remaining = Vec::new();
        for (idx, plat) in clean.iter().enumerate() {
            if cancel.is_cancelled() || !tasks::owns(&shared.db, claim).unwrap_or(false) {
                remaining.extend(clean[idx..].iter().cloned());
                if !results.is_empty() {
                    let rem_job = super::social::PostJob {
                        text: job.text.clone(),
                        platforms: remaining,
                    };
                    if let Ok(state_json) = serde_json::to_string(&rem_job) {
                        let _ = tasks::fail_with_state(
                            &shared.db,
                            claim,
                            &format!(
                                "Cancelled mid-publish:\n{}",
                                super::social::summary(&results, &attempted)
                            ),
                            Some(&state_json),
                        );
                    }
                }
                bail!("Post task cancelled or claim ownership lost");
            }
            let r = tokio::select! {
                _ = cancel.cancelled() => {
                    remaining.extend(clean[idx..].iter().cloned());
                    if !results.is_empty() {
                        let rem_job = super::social::PostJob {
                            text: job.text.clone(),
                            platforms: remaining,
                        };
                        if let Ok(state_json) = serde_json::to_string(&rem_job) {
                            let _ = tasks::fail_with_state(
                                &shared.db,
                                claim,
                                &format!(
                                    "Cancelled mid-publish:\n{}",
                                    super::social::summary(&results, &attempted)
                                ),
                                Some(&state_json),
                            );
                        }
                    }
                    bail!("Post task cancelled");
                }
                res = super::social::publish(
                    &shared.browser,
                    &shared.dir,
                    &job.text,
                    std::slice::from_ref(plat),
                ) => res.into_iter().next().unwrap_or_else(|| Err(anyhow::anyhow!("no result"))),
            };
            attempted.push(plat.clone());
            if r.is_err() {
                remaining.push(plat.clone());
            }
            results.push(r);
        }
        ensure_active(&shared.db, claim, &cancel)?;
        let summary = super::social::summary(&results, &attempted);
        let ok_count = results.iter().filter(|r| r.is_ok()).count();
        if ok_count == 0 {
            super::outbox::say(
                &shared.db,
                sink.as_ref(),
                "task",
                &format!("Post failed \"{}\"", claim.task.title),
                &summary,
            );
            tasks::fail(&shared.db, claim, &summary)?;
        } else if !remaining.is_empty() {
            let rem_job = super::social::PostJob {
                text: job.text,
                platforms: remaining,
            };
            let rem_state = serde_json::to_string(&rem_job)?;
            super::outbox::say(
                &shared.db,
                sink.as_ref(),
                "task",
                &format!("Partially published \"{}\"", claim.task.title),
                &summary,
            );
            tasks::fail_with_state(&shared.db, claim, &summary, Some(&rem_state))?;
        } else {
            super::outbox::say(
                &shared.db,
                sink.as_ref(),
                "task",
                &format!("Published \"{}\"", claim.task.title),
                &summary,
            );
            tasks::finish(&shared.db, claim, &summary, None)?;
        }
        return Ok(());
    }

    if claim.task.kind == "feed" {
        let mut watch: super::social::FeedWatch = serde_json::from_str(&claim.task.state)?;
        let xml = tokio::select! {
            _ = cancel.cancelled() => bail!("Feed task cancelled"),
            r = super::tools::fetch_raw(&watch.url) => r?,
        };
        ensure_active(&shared.db, claim, &cancel)?;
        let (feed_title, items, first) = super::social::feed_peek(&watch, &xml);
        if first {
            super::social::feed_mark_seen(&mut watch, &items);
            let summary = "Baseline recorded (0 new items)".to_owned();
            tasks::finish(
                &shared.db,
                claim,
                &summary,
                Some(&serde_json::to_string(&watch)?),
            )?;
            return Ok(());
        }

        let mut inserted_items = Vec::new();
        let mut insert_err: Option<String> = None;
        if watch.to_ideas {
            for item in &items {
                ensure_active(&shared.db, claim, &cancel)?;
                match super::social::idea_add(
                    &shared.db,
                    &item.title,
                    &format!("{}\n\n{}", item.link, item.summary),
                    &watch.url,
                ) {
                    Ok(_) => inserted_items.push(item.clone()),
                    Err(e) => {
                        insert_err = Some(format!("{e:#}"));
                    }
                }
            }
            super::social::feed_mark_seen(&mut watch, &inserted_items);
        } else {
            super::social::feed_mark_seen(&mut watch, &items);
            inserted_items = items.clone();
        }

        ensure_active(&shared.db, claim, &cancel)?;
        if !inserted_items.is_empty() {
            let titles = inserted_items
                .iter()
                .map(|i| i.title.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            super::outbox::say(
                &shared.db,
                sink.as_ref(),
                "task",
                &format!(
                    "Feed \"{}\"",
                    if feed_title.is_empty() {
                        &claim.task.title
                    } else {
                        &feed_title
                    }
                ),
                &format!(
                    "{} new item(s): {}",
                    inserted_items.len(),
                    preview(&titles, 200)
                ),
            );
        }
        if let Some(err) = insert_err {
            let state_json = serde_json::to_string(&watch)?;
            tasks::fail_with_state(
                &shared.db,
                claim,
                &format!(
                    "One or more feed items failed to insert into ideas ({err}); failed items kept pending for retry"
                ),
                Some(&state_json),
            )?;
            return Ok(());
        }
        let summary = format!("{} new items", inserted_items.len());
        tasks::finish(
            &shared.db,
            claim,
            &summary,
            Some(&serde_json::to_string(&watch)?),
        )?;
        return Ok(());
    }

    if claim.task.kind == "inbound" {
        return run_inbound(shared, sink, claim, cancel).await;
    }

    if claim.task.kind == "autopilot" {
        let mut state: AutopilotState = serde_json::from_str(&claim.task.state)?;
        state.iteration += 1;
        let prompt = format!(
            "Objective: {}\n\nIteration: {} of {}\nPrevious best progress: {}%\n\nLog so far:\n{}\n\n\
             Take action to advance toward the objective using available tools.\n\
             At the very end of your response, you MUST include these two lines:\n\
             PROGRESS: <0-100>%\n\
             STATUS: DONE|CONTINUE|BLOCKED",
            state.objective,
            state.iteration,
            state.max_iterations,
            state.best_progress,
            if state.log.is_empty() { "(start of run)".to_owned() } else { state.log.join("\n") }
        );
        let cfg = shared.cfg();
        let provider = shared.provider(&cfg)?;
        let bg: Arc<dyn Sink> = Arc::new(BackgroundSink(sink.clone()));
        let opts = TurnOptions {
            background: true,
            workflow: Some("quick".into()),
            ..TurnOptions::default()
        };
        let answer = run_turn(
            shared.clone(),
            provider,
            bg,
            cfg,
            &prompt,
            opts,
            cancel.clone(),
        )
        .await?;

        let progress_re = regex::Regex::new(r"(?i)PROGRESS:\s*(\d+)%").unwrap();
        let status_re = regex::Regex::new(r"(?i)STATUS:\s*(DONE|CONTINUE|BLOCKED)").unwrap();
        let progress = progress_re
            .captures(&answer)
            .and_then(|c| c[1].parse::<u32>().ok())
            .unwrap_or(state.best_progress)
            .min(100);
        let status = status_re
            .captures(&answer)
            .map(|c| c[1].to_uppercase())
            .unwrap_or_else(|| "CONTINUE".into());

        if progress > state.best_progress {
            state.best_progress = progress;
            state.stalls = 0;
        } else {
            state.stalls += 1;
        }
        state.log.push(format!(
            "Iter {}: {}% ({}) - {}",
            state.iteration,
            progress,
            status,
            preview(&answer, 120)
        ));
        let updated_state = serde_json::to_string(&state)?;

        if status == "DONE" && progress == 100 {
            tasks::finish_final(
                &shared.db,
                claim,
                &format!("Objective completed ({progress}%): {answer}"),
                Some(&updated_state),
            )?;
            super::outbox::say(
                &shared.db,
                sink.as_ref(),
                "task",
                &format!("Autopilot completed: {}", claim.task.title),
                &preview(&answer, 300),
            );
        } else if status == "BLOCKED" {
            tasks::stop_final(
                &shared.db,
                claim,
                "blocked",
                &format!("Blocked at {progress}%: {answer}"),
                Some(&updated_state),
            )?;
            super::outbox::say(
                &shared.db,
                sink.as_ref(),
                "task",
                &format!("Autopilot blocked: {}", claim.task.title),
                &format!("Blocked at {progress}%: {}", preview(&answer, 200)),
            );
        } else if state.stalls >= 3 {
            tasks::stop_final(
                &shared.db,
                claim,
                "interrupted",
                &format!("Stopped after 3 stalls at {}%", state.best_progress),
                Some(&updated_state),
            )?;
            super::outbox::say(
                &shared.db,
                sink.as_ref(),
                "task",
                &format!("Autopilot stalled: {}", claim.task.title),
                &format!(
                    "No progress for 3 iterations (stuck at {}%)",
                    state.best_progress
                ),
            );
        } else if state.iteration >= state.max_iterations {
            tasks::stop_final(
                &shared.db,
                claim,
                "interrupted",
                &format!(
                    "Reached max iterations ({}) at {}%",
                    state.max_iterations, state.best_progress
                ),
                Some(&updated_state),
            )?;
            super::outbox::say(
                &shared.db,
                sink.as_ref(),
                "task",
                &format!("Autopilot reached max iterations: {}", claim.task.title),
                &format!(
                    "Finished {} iterations at {}%",
                    state.iteration, state.best_progress
                ),
            );
        } else {
            tasks::finish(
                &shared.db,
                claim,
                &format!("Iter {} ({}%): {}", state.iteration, progress, status),
                Some(&updated_state),
            )?;
        }
        return Ok(());
    }

    let cfg = shared.cfg();
    let provider = shared.provider(&cfg)?;
    let bg: Arc<dyn Sink> = Arc::new(BackgroundSink(sink.clone()));
    let opts = TurnOptions {
        background: true,
        workflow: Some("quick".into()),
        ..TurnOptions::default()
    };
    let (answer, reached_end) = super::board::watch(super::questions::in_task(
        claim.task.id.clone(),
        run_turn(
            shared.clone(),
            provider,
            bg,
            cfg,
            &claim.task.prompt,
            opts,
            cancel.clone(),
        ),
    ))
    .await;
    let answer = match answer {
        Ok(a) => a,
        // It asked the user something: park it until they answer (survives a restart).
        Err(_) if super::questions::pending_for(&shared.db, &claim.task.id).is_some() => {
            let q = super::questions::pending_for(&shared.db, &claim.task.id).unwrap_or_default();
            return park_for_answer(shared, sink, claim, &q);
        }
        Err(e) if cancel.is_cancelled() => {
            tasks::interrupt(
                &shared.db,
                claim,
                &format!("Stopped: {e}. Review completed effects before retrying."),
            )?;
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    // It said it cannot go on without the user, in whatever language.
    if let Some(w) = super::workmethod::waiting(&answer) {
        super::questions::park(&shared.db, &claim.task.id, &w.ask)?;
        return park_for_answer(shared, sink, claim, &w.ask);
    }
    if reached_end == Some(false) {
        tasks::fail_with_result(
            &shared.db,
            claim,
            "It stopped before it was finished.",
            &answer,
        )?;
        return Ok(());
    }
    if tasks::finish(&shared.db, claim, &answer, None)? {
        super::outbox::say(
            &shared.db,
            sink.as_ref(),
            "task",
            &format!("Background task \"{}\" finished", claim.task.title),
            &preview(&answer, 300),
        );
    }
    Ok(())
}

/// A run started by a webhook, Gmail or an A2A agent: the route's workflow,
/// the inbound tool gate (via the prompt's marker), then the optional callback.
async fn run_inbound(
    shared: &Arc<Shared>,
    sink: &Arc<dyn Sink>,
    claim: &Claim,
    cancel: CancellationToken,
) -> Result<()> {
    let state: serde_json::Value = serde_json::from_str(&claim.task.state).unwrap_or_default();
    let event_id = state["event_id"].as_str().unwrap_or("").to_owned();
    let notify = state["notify"].as_bool().unwrap_or(true);
    let mut workflow = state["workflow"].as_str().unwrap_or("quick").to_owned();
    if super::workflow::load(&shared.workflows_dir(), &workflow).is_err() {
        workflow = "quick".into();
    }
    let cfg = shared.cfg();
    let provider = shared.provider(&cfg)?;
    let bg: Arc<dyn Sink> = Arc::new(BackgroundSink(sink.clone()));
    let opts = TurnOptions {
        background: true,
        workflow: Some(workflow),
        ..TurnOptions::default()
    };
    let (outcome, reached_end) = super::board::watch(run_turn(
        shared.clone(),
        provider,
        bg,
        cfg,
        &claim.task.prompt,
        opts,
        cancel.clone(),
    ))
    .await;
    let (ok, text) = match &outcome {
        Ok(a) => (reached_end != Some(false), a.clone()),
        Err(e) => (false, format!("{e:#}")),
    };
    if !event_id.is_empty() {
        match super::inbound::complete(&shared.db, &event_id, ok, &text) {
            Ok(Some((url, body, hook, hops))) => {
                let dir = shared.dir.clone();
                tokio::spawn(async move {
                    if let Err(e) =
                        super::inbound::send_callback(&dir, &url, &body, &hook, hops).await
                    {
                        tracing::warn!("inbound callback to {url} failed: {e:#}");
                    }
                });
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("inbound event update failed: {e:#}"),
        }
    }
    let answer = match outcome {
        Ok(a) => a,
        Err(e) if cancel.is_cancelled() => {
            tasks::interrupt(
                &shared.db,
                claim,
                &format!("Stopped: {e}. Review completed effects before retrying."),
            )?;
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    if reached_end == Some(false) {
        tasks::fail_with_result(
            &shared.db,
            claim,
            "It stopped before it was finished.",
            &answer,
        )?;
        return Ok(());
    }
    if tasks::finish(&shared.db, claim, &answer, None)? && notify {
        super::outbox::say(
            &shared.db,
            sink.as_ref(),
            "task",
            &claim.task.title,
            &preview(&answer, 300),
        );
    }
    Ok(())
}
