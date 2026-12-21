//! What a worker has really done so far, recorded by Ghost while it happens.
//!
//! Two things rest on it. A worker that runs out of time loses nothing: its steps and
//! what they returned are here, and the next attempt starts from them. And the verifier
//! judges from what the tools returned, not from what the worker says they returned.
//!
//! Pure bookkeeping (no database, network or model calls).

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Characters kept of one tool result.
const KEEP: usize = 20_000;
/// Characters kept of all results together; the oldest are shortened first.
const KEEP_ALL: usize = 600_000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    pub tool: String,
    /// What it was called on ("hackerone.com"), empty when nothing short says it.
    pub what: String,
    pub ok: bool,
    pub ms: u64,
    pub text: String,
}

#[derive(Default)]
struct Inner {
    seen: Vec<Seen>,
    said: String,
}

pub struct WorkLog {
    started: Instant,
    /// After this the worker is told to write down what it has.
    soft: Duration,
    hard: Duration,
    /// Most model calls; 0 leaves it to the settings.
    pub max_rounds: usize,
    inner: Mutex<Inner>,
}

tokio::task_local! {
    static LOG: Arc<WorkLog>;
}

pub async fn scoped<T>(log: Arc<WorkLog>, future: impl Future<Output = T>) -> T {
    LOG.scope(log, future).await
}

pub fn current() -> Option<Arc<WorkLog>> {
    LOG.try_with(Arc::clone).ok()
}

/// Record a finished tool call of the worker running in this task, if there is one.
pub fn record(tool: &str, what: &str, ok: bool, ms: u64, text: &str) {
    if let Some(log) = current() {
        log.add(Seen {
            tool: tool.into(),
            what: what.into(),
            ok,
            ms,
            text: text.into(),
        });
    }
}

/// Record what the worker's model wrote.
pub fn said(text: &str) {
    if let Some(log) = current() {
        log.lock().said = text.trim().to_owned();
    }
}

fn cut(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((at, _)) => format!("{} …", &s[..at]),
        None => s.to_owned(),
    }
}

impl WorkLog {
    pub fn new(hard: Duration, max_rounds: usize) -> Arc<Self> {
        Arc::new(Self {
            started: Instant::now(),
            soft: hard.mul_f32(0.75),
            hard,
            max_rounds,
            inner: Mutex::default(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn add(&self, mut s: Seen) {
        s.text = cut(&s.text, KEEP);
        let mut inner = self.lock();
        inner.seen.push(s);
        let mut total: usize = inner.seen.iter().map(|s| s.text.len()).sum();
        for old in inner.seen.iter_mut() {
            if total <= KEEP_ALL {
                break;
            }
            let before = old.text.len();
            old.text = cut(&old.text, 600);
            total -= before - old.text.len().min(before);
        }
    }

    /// Time to stop working and write down the result.
    pub fn must_wrap_up(&self) -> bool {
        self.started.elapsed() >= self.soft
    }

    pub fn time_left(&self) -> Duration {
        self.hard.saturating_sub(self.started.elapsed())
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.lock().seen.clone()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().seen.is_empty()
    }

    /// Everything the tools returned, to look facts up in.
    pub fn texts(&self) -> Vec<String> {
        self.lock()
            .seen
            .iter()
            .map(|s| format!("{} {}\n{}", s.tool, s.what, s.text))
            .collect()
    }

    /// The recorded calls and what they returned, for someone who has to judge the work.
    /// `pick` shortens one result to a number of characters.
    pub fn evidence(&self, budget: usize, pick: impl Fn(&str, usize) -> String) -> String {
        let seen = self.seen();
        if seen.is_empty() {
            return String::new();
        }
        const SHOWN: usize = 40;
        let skip = seen.len().saturating_sub(SHOWN);
        let each = (budget / seen.len().min(SHOWN)).clamp(160, 1_800);
        let mut out = String::new();
        if skip > 0 {
            out.push_str(&format!("({skip} earlier calls not shown)\n"));
        }
        for (i, s) in seen.iter().enumerate().skip(skip) {
            let name = format!("{} {}", s.tool, s.what);
            out.push_str(&format!(
                "{}. {} — {}\n{}\n",
                i + 1,
                cut(name.trim(), 160),
                if s.ok { "worked" } else { "failed" },
                pick(s.text.trim(), each)
            ));
        }
        out
    }

    /// What can be handed on when the worker was cut off before it could report:
    /// None when it had got nowhere.
    pub fn partial(&self, why: &str) -> Option<String> {
        let (seen, said) = {
            let inner = self.lock();
            (inner.seen.clone(), inner.said.clone())
        };
        let good: Vec<&Seen> = seen
            .iter()
            .filter(|s| s.ok && !s.text.trim().is_empty())
            .collect();
        if good.is_empty() {
            return None;
        }
        let mut out =
            String::from("RESULT: not finished; this is what was found before it was stopped\n");
        if said.chars().count() >= 80 {
            out.push_str(&format!("{}\n", cut(&said, 2_500)));
        }
        out.push_str("EVIDENCE: what the tools returned\n");
        for s in good.iter().rev().take(12).rev() {
            let name = format!("{} {}", s.tool, s.what);
            let text: String = s.text.split_whitespace().collect::<Vec<_>>().join(" ");
            out.push_str(&format!(
                "- {}: {}\n",
                cut(name.trim(), 120),
                cut(&text, 400)
            ));
        }
        out.push_str(&format!("NOT DONE: {why}\n"));
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log() -> Arc<WorkLog> {
        WorkLog::new(Duration::from_secs(100), 0)
    }

    fn add(l: &WorkLog, tool: &str, ok: bool, text: &str) {
        l.add(Seen {
            tool: tool.into(),
            what: "x".into(),
            ok,
            ms: 1,
            text: text.into(),
        });
    }

    #[test]
    fn nothing_found_means_nothing_to_hand_on() {
        let l = log();
        assert_eq!(l.partial("stopped"), None);
        add(&l, "fetch_url", false, "404");
        assert_eq!(l.partial("stopped"), None);
        add(&l, "fetch_url", true, "Program A pays $500");
        let p = l.partial("the time ran out").unwrap();
        assert!(
            p.contains("Program A pays $500")
                && p.contains("NOT DONE: the time ran out")
                && !p.contains("404"),
            "{p}"
        );
    }

    #[test]
    fn long_results_are_bounded_and_the_newest_stay_whole() {
        let l = log();
        for _ in 0..60 {
            add(&l, "read_file", true, &"हिंदी text ".repeat(4_000));
        }
        let seen = l.seen();
        assert!(seen.iter().map(|s| s.text.len()).sum::<usize>() <= KEEP_ALL + KEEP * 4);
        assert!(seen.last().unwrap().text.chars().count() > 10_000);
        assert!(seen[0].text.chars().count() <= 602);
    }

    #[test]
    fn evidence_names_each_call_and_whether_it_worked() {
        let l = log();
        add(&l, "run_shell", true, "Default browser: Edge");
        add(&l, "browser_navigate", false, "timed out");
        let e = l.evidence(4_000, |t, n| t.chars().take(n).collect());
        assert!(
            e.contains("1. run_shell x — worked\nDefault browser: Edge"),
            "{e}"
        );
        assert!(e.contains("2. browser_navigate x — failed"), "{e}");
    }

    #[test]
    fn it_says_when_to_stop() {
        assert!(!log().must_wrap_up());
        assert!(WorkLog::new(Duration::ZERO, 0).must_wrap_up());
    }

    #[tokio::test]
    async fn calls_are_recorded_only_inside_a_worker() {
        record("a", "", true, 1, "outside");
        let l = log();
        scoped(l.clone(), async {
            record("b", "", true, 1, "inside");
            said("done");
        })
        .await;
        assert_eq!(l.seen().len(), 1);
        assert_eq!(l.seen()[0].text, "inside");
    }
}
