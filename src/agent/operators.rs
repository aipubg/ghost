//! Operators: long-lived, stateful agents that wake on a schedule (idea from
//! OpenJarvis' operators and morning digest, written for Ghost).
//!
//! An operator has a protocol (how it works, step by step), a schedule (5-field
//! cron, or an interval in seconds), and a private state it carries from run to
//! run: each run sees the last state and ends with a new one in `<state>…</state>`.
//! Runs are quiet unless there is news: an answer of exactly `QUIET` is kept in
//! history without a notification. A "speak" operator reads its result aloud,
//! which makes the morning briefing a real spoken briefing.
//!
//! Definitions live in %APPDATA%\Ghost\operators.json; state and run history in
//! agent.db. Every built-in starts switched off.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::db::Db;
use super::{Shared, Sink};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Operator {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub enabled: bool,
    /// Five-field cron ("0 8 * * *"), or "every N" seconds ("every 600").
    pub schedule: String,
    /// How the operator works, step by step.
    pub protocol: String,
    /// Read the result aloud when it is not QUIET.
    #[serde(default)]
    pub speak: bool,
    /// Workflow to run with (quick, research, …).
    #[serde(default = "quick")]
    pub workflow: String,
}

fn quick() -> String {
    "quick".into()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Operators {
    #[serde(default)]
    pub operators: Vec<Operator>,
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join("operators.json")
}

fn op(
    id: &str,
    name: &str,
    description: &str,
    schedule: &str,
    speak: bool,
    workflow: &str,
    protocol: &str,
) -> Operator {
    Operator {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        enabled: false,
        schedule: schedule.into(),
        protocol: protocol.trim().into(),
        speak,
        workflow: workflow.into(),
    }
}

/// Built-in operators, all off until the user switches them on.
pub fn templates() -> Vec<Operator> {
    vec![
        op("morning_briefing", "Morning briefing", "A short spoken briefing every morning: date, weather, headlines, your tasks and reminders.",
           "0 8 * * *", true, "quick", r#"
You prepare the user's morning briefing, which is read aloud.
1. Note today's date and day.
2. If the user's city is known (profile or memory), get today's weather with the weather tool.
3. Find the 3 most important world and technology headlines of the last 24 hours with web_search. Skip anything already in your state.
4. Check list_tasks for background tasks and reminders due today.
5. Use recall for anything the user asked to be reminded about today.
Write it as warm spoken text, under 130 words, no lists or markdown, greeting the user first.
Put the headlines you used in the new state so tomorrow's briefing doesn't repeat them."#),
        op("news_digest", "News digest", "Tracks topics you care about and writes a deduplicated digest each morning.",
           "30 8 * * *", false, "research", r#"
You keep a daily news digest on the topics in your state (start with: AI, Rust, India tech news, if there are none).
1. For each topic, use web_search to find what changed in the last 24 hours; pick at most 3 stories per topic.
2. Skip any story already listed in your state.
3. Write the digest: a heading per topic, one line per story with its source, then 3 key takeaways.
In the new state keep the topic list and the titles you reported (last 40)."#),
        op("system_monitor", "System monitor", "Checks CPU, memory and disk every 10 minutes and tells you only when something is wrong.",
           "every 600", false, "quick", r#"
You watch the health of this PC.
1. Run system_monitor.
2. Compare with the baseline in your state. A problem is: CPU above 90% or memory above 90% for two checks in a row, a drive under 10% free, or a process using far more memory than before.
3. If nothing is wrong, answer exactly QUIET.
4. If something is wrong, answer in two short sentences: what is wrong and what to do.
Keep a rolling baseline (averages) and any open problem in the new state."#),
        op("knowledge_curator", "Knowledge curator", "Every evening, saves the important facts from today's conversations to memory.",
           "0 21 * * *", false, "quick", r#"
You curate the user's long-term memory.
1. Use search_conversations for today's important topics (try words like "remember", "my", "deadline", "project", and names you see).
2. For each lasting fact about the user, their projects, people or preferences, check recall first; remember it only if it is new.
3. Never store secrets, keys or passwords.
If nothing new was found, answer exactly QUIET; otherwise list what you saved in one short line each.
Keep the dates you already processed in the new state."#),
        op("researcher", "Weekly researcher", "Follows one research question each week and reports new findings with sources.",
           "0 10 * * 1", false, "research", r#"
You follow the research question in your state (if there is none, answer exactly QUIET and set state to: question = "").
1. Search for new sources since the last run.
2. Read the 2-3 best with fetch_url.
3. Report only new findings, each with its source link, then what changed since last week.
Keep the question, the sources you already read and a 5-line running summary in the new state."#),
    ]
}

impl Operators {
    /// Saved operators, or the built-in templates on first use.
    pub fn load(dir: &Path) -> Result<Self> {
        let f = path(dir);
        if !f.exists() {
            return Ok(Self {
                operators: templates(),
            });
        }
        let t = std::fs::read_to_string(&f)?;
        serde_json::from_str(t.trim_start_matches('\u{feff}'))
            .with_context(|| format!("{} is not valid JSON", f.display()))
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let f = path(dir);
        let tmp = f.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, &f)?;
        Ok(())
    }

    pub fn upsert(&mut self, o: Operator) -> Result<()> {
        self.upsert_in(o, &crate::config::Config::dir().join("workflows"))
    }

    /// Save an operator, checking its workflow against the built-ins and `workflows_dir`.
    pub fn upsert_in(&mut self, mut o: Operator, workflows_dir: &Path) -> Result<()> {
        o.id = o.id.trim().to_lowercase();
        if o.id.is_empty() {
            o.id = o
                .name
                .trim()
                .to_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect::<String>()
                .trim_matches('_')
                .to_owned();
        }
        if o.id.is_empty()
            || o.id.len() > 40
            || !o
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            bail!("id: letters, digits, _ and - only");
        }
        if o.name.trim().is_empty() {
            bail!("give the operator a name");
        }
        if o.protocol.trim().is_empty() {
            bail!("write the operator's protocol");
        }
        Schedule::parse(&o.schedule)?;
        o.workflow = o.workflow.trim().to_owned();
        if o.workflow.is_empty() {
            o.workflow = "quick".into();
        } else if !super::workflow::exists(workflows_dir, &o.workflow) {
            bail!(
                "there is no workflow named {:?}; pick a built-in one or add {}.yaml",
                o.workflow,
                o.workflow
            );
        }
        match self.operators.iter_mut().find(|x| x.id == o.id) {
            Some(x) => *x = o,
            None => self.operators.push(o),
        }
        Ok(())
    }
}

// ── Schedule ─────────────────────────────────────────────────────────────────

pub enum Schedule {
    Cron(super::ghost_claw::CronSpec),
    Every(i64),
}

impl Schedule {
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        if let Some(n) = s.strip_prefix("every") {
            let secs: i64 = n
                .trim()
                .trim_end_matches('s')
                .parse()
                .context("write e.g. \"every 600\" (seconds)")?;
            if secs < 60 {
                bail!("run at most once a minute (every 60 or more)");
            }
            return Ok(Schedule::Every(secs));
        }
        super::ghost_claw::CronSpec::parse(s)
            .map(Schedule::Cron)
            .map_err(|e| anyhow::anyhow!(e))
    }

    /// Next run after `after_ms` (local time for cron), within a year.
    pub fn next_after(&self, after_ms: i64) -> Option<i64> {
        match self {
            Schedule::Every(secs) => Some(after_ms + secs * 1000),
            Schedule::Cron(spec) => {
                use chrono::{Duration, Local, TimeZone, Timelike};
                let start = Local.timestamp_millis_opt(after_ms).single()?;
                let mut t = start.with_second(0)?.with_nanosecond(0)? + Duration::minutes(1);
                for _ in 0..(366 * 24 * 60) {
                    if spec.matches(&t) {
                        return Some(t.timestamp_millis());
                    }
                    t += Duration::minutes(1);
                }
                None
            }
        }
    }
}

// ── State and history ────────────────────────────────────────────────────────

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS ghost_operator_state (op_id TEXT PRIMARY KEY, state TEXT NOT NULL, last_run INTEGER NOT NULL, runs INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS ghost_operator_runs (id INTEGER PRIMARY KEY, op_id TEXT NOT NULL, ts INTEGER NOT NULL, ms INTEGER NOT NULL,
                ok INTEGER NOT NULL, quiet INTEGER NOT NULL, output TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS ghost_operator_runs_op ON ghost_operator_runs(op_id, ts);",
        )?;
        Ok(())
    })
}

fn state_of(db: &Db, id: &str) -> (String, i64, i64) {
    db.with(|c| {
        Ok(c.query_row(
            "SELECT state, last_run, runs FROM ghost_operator_state WHERE op_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?)
    })
    .unwrap_or((String::new(), 0, 0))
}

/// Mark a run as started (so a slow run is never started twice).
fn mark_started(db: &Db, id: &str, now: i64) -> Result<()> {
    db.with(|c| {
        c.execute(
            "INSERT INTO ghost_operator_state (op_id, state, last_run, runs) VALUES (?1, '', ?2, 0)
                   ON CONFLICT(op_id) DO UPDATE SET last_run = ?2",
            rusqlite::params![id, now],
        )?;
        Ok(())
    })
}

fn finish(
    db: &Db,
    id: &str,
    ts: i64,
    ms: u64,
    ok: bool,
    quiet: bool,
    output: &str,
    new_state: Option<&str>,
) -> Result<()> {
    db.with(|c| {
        c.execute("INSERT INTO ghost_operator_runs (op_id, ts, ms, ok, quiet, output) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![id, ts, ms as i64, ok as i64, quiet as i64, output.chars().take(8_000).collect::<String>()])?;
        c.execute("DELETE FROM ghost_operator_runs WHERE op_id = ?1 AND id NOT IN (SELECT id FROM ghost_operator_runs WHERE op_id = ?1 ORDER BY ts DESC LIMIT 50)", [id])?;
        match new_state {
            Some(s) => c.execute("UPDATE ghost_operator_state SET state = ?2, runs = runs + 1 WHERE op_id = ?1", rusqlite::params![id, s.chars().take(6_000).collect::<String>()])?,
            None => c.execute("UPDATE ghost_operator_state SET runs = runs + 1 WHERE op_id = ?1", [id])?,
        };
        Ok(())
    })
}

pub fn reset_state(db: &Db, id: &str) -> Result<()> {
    db.with(|c| {
        c.execute(
            "UPDATE ghost_operator_state SET state = '' WHERE op_id = ?1",
            [id],
        )?;
        Ok(())
    })
}

/// Split the answer into what to show and the new state.
pub fn split_state(answer: &str) -> (String, Option<String>) {
    let (Some(a), Some(b)) = (answer.rfind("<state>"), answer.rfind("</state>")) else {
        return (answer.trim().to_owned(), None);
    };
    if b < a {
        return (answer.trim().to_owned(), None);
    }
    let state = answer[a + 7..b].trim().to_owned();
    let shown = format!("{}{}", &answer[..a], &answer[b + 8..])
        .trim()
        .to_owned();
    (shown, Some(state))
}

/// "QUIET", however a model wraps it: "QUIET — all normal.", "Nothing new found.\n\nQUIET",
/// and "QUIT", which small models write for it.
pub fn is_quiet(shown: &str) -> bool {
    let bare = |s: &str| {
        s.trim()
            .trim_matches(|c: char| matches!(c, '.' | '*' | '`' | '"' | '!' | ' '))
            .to_owned()
    };
    let word = |s: &str| {
        matches!(bare(s).as_str(), "QUIET" | "QUIT") || bare(s).eq_ignore_ascii_case("quiet")
    };
    let t = shown.trim().trim_start_matches(['*', '`', '"']);
    let leads = ["QUIET", "QUIT"].iter().any(|w| {
        t.strip_prefix(w).is_some_and(|rest| {
            rest.trim_start_matches(['*', '`', '"', ' '])
                .starts_with(['—', '–', '-', ':', '.', ',', '\n'])
        })
    });
    word(shown) || leads || shown.trim().lines().last().is_some_and(word)
}

/// What code can decide without a model. The health check runs every ten minutes, day and
/// night; a model is only worth asking when a number is out of bounds. None means ask.
fn decide_without_model(o: &Operator) -> Option<String> {
    let original = templates().into_iter().find(|t| t.id == o.id)?;
    // Only for the protocol this code stands for, not one the user has rewritten.
    if o.id != "system_monitor" || original.protocol != o.protocol {
        return None;
    }
    let script = "$os = Get-CimInstance Win32_OperatingSystem; \
        $cpu = (Get-CimInstance Win32_Processor | Measure-Object -Property LoadPercentage -Average).Average; \
        $mem = 100 * (1 - $os.FreePhysicalMemory / $os.TotalVisibleMemorySize); \
        $low = @(Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3' | Where-Object { $_.Size -gt 0 -and 100 * $_.FreeSpace / $_.Size -lt 10 } | ForEach-Object { $_.DeviceID }) -join ','; \
        $top = (Get-Process | Measure-Object -Property WorkingSet64 -Maximum).Maximum / 1KB; \
        Write-Output ('{0:0}|{1:0}|{2}|{3:0}' -f $cpu, $mem, $low, (100 * $top / $os.TotalVisibleMemorySize))";
    let out = super::tools::hidden_command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()?;
    healthy(&String::from_utf8_lossy(&out.stdout))
}

/// "cpu|memory|low drives|largest process", the numbers in percent. None when any is out of
/// bounds or could not be read.
fn healthy(line: &str) -> Option<String> {
    let parts: Vec<&str> = line.trim().split('|').collect();
    let [cpu, mem, low, top] = parts.as_slice() else {
        return None;
    };
    let n = |s: &str| s.trim().parse::<f64>().ok();
    let (cpu, mem, top) = (n(cpu)?, n(mem)?, n(top)?);
    (cpu <= 90.0 && mem <= 90.0 && low.trim().is_empty() && top <= 40.0)
        .then(|| format!("Checked without a model: CPU {cpu}%, memory {mem}%, every drive above 10% free, largest process {top}% of memory."))
}

fn request_for(o: &Operator, state: &str) -> String {
    format!(
        "[Operator: {}] You are an operator: an agent that runs on a schedule and remembers state between runs.\n\n## Protocol\n{}\n\n## Your state from the last run\n{}\n\n## Finish\nAnswer for the user (or exactly QUIET when there is nothing worth telling). Then, at the very end, write the state to keep for next time inside <state>…</state> (plain text or JSON, under 4000 characters).",
        o.name, o.protocol, if state.trim().is_empty() { "(empty: this is the first run)" } else { state }
    )
}

// ── Running ──────────────────────────────────────────────────────────────────

/// Lines from an operator run stay out of the chat; notices and artifacts pass through.
struct QuietSink(Arc<dyn Sink>);
impl Sink for QuietSink {
    fn line(&self, _line: &str) {}
    fn notify(&self, title: &str, body: &str) {
        self.0.notify(title, body);
    }
    fn artifact(&self, a: &Value) {
        self.0.artifact(a);
    }
    fn takeover(&self, s: &Value) {
        self.0.takeover(s);
    }
}

/// Longest a routine may run before it is stopped.
const OPERATOR_LIMIT_SECS: u64 = 15 * 60;

fn running() -> &'static Mutex<HashSet<String>> {
    static R: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Run one operator now. Never runs the same operator twice at once.
pub async fn run_now(shared: Arc<Shared>, sink: Arc<dyn Sink>, o: Operator) -> Result<String> {
    if !running().lock().unwrap().insert(o.id.clone()) {
        bail!("{} is already running", o.name);
    }
    struct Done(String);
    impl Drop for Done {
        fn drop(&mut self) {
            running().lock().unwrap().remove(&self.0);
        }
    }
    let _done = Done(o.id.clone());

    let now = super::text::unix_ms();
    mark_started(&shared.db, &o.id, now)?;
    let (state, _, _) = state_of(&shared.db, &o.id);
    let cfg = shared.cfg();
    let started = Instant::now();
    let checked = {
        let o = o.clone();
        tokio::task::spawn_blocking(move || decide_without_model(&o))
            .await
            .unwrap_or_default()
    };
    if let Some(facts) = checked {
        finish(
            &shared.db,
            &o.id,
            now,
            started.elapsed().as_millis() as u64,
            true,
            true,
            "QUIET",
            Some(&facts),
        )?;
        return Ok("QUIET".into());
    }
    // Owned by the run registry: stop/shutdown reach it, and it cannot run past its time limit.
    let run = super::runs::start(
        Some(&shared),
        super::runs::Start {
            kind: "operator",
            title: &o.name,
            parent: None,
            parent_token: None,
            deadline: Some(std::time::Duration::from_secs(OPERATOR_LIMIT_SECS)),
        },
    );
    let token = run.token.clone();
    let result = run
        .bounded(async {
            let provider = shared.provider(&cfg)?;
            let opts = super::TurnOptions {
                background: true,
                workflow: Some(o.workflow.clone()),
                ..super::TurnOptions::default()
            };
            let quiet_sink: Arc<dyn Sink> = Arc::new(QuietSink(sink.clone()));
            super::run_turn(
                shared.clone(),
                provider,
                quiet_sink,
                cfg.clone(),
                &request_for(&o, &state),
                opts,
                token,
            )
            .await
        })
        .await;
    run.finish_with(&result);
    let ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(answer) => {
            let (shown, new_state) = split_state(&answer);
            let quiet = is_quiet(&shown);
            finish(
                &shared.db,
                &o.id,
                now,
                ms,
                true,
                quiet,
                &shown,
                new_state.as_deref(),
            )?;
            if !quiet {
                super::outbox::say(
                    &shared.db,
                    sink.as_ref(),
                    "routine",
                    &o.name,
                    &super::text::preview(&shown, 220),
                );
                if o.speak {
                    sink.speak(&shown);
                }
            }
            Ok(shown)
        }
        Err(e) => {
            let msg = format!("{e:#}");
            finish(&shared.db, &o.id, now, ms, false, false, &msg, None)?;
            super::outbox::say(
                &shared.db,
                sink.as_ref(),
                "routine",
                &format!("{} failed", o.name),
                &super::text::preview(&msg, 200),
            );
            Err(e)
        }
    }
}

/// Start every enabled operator whose time has come (called by the background runner).
pub fn has_running() -> bool {
    !running().lock().unwrap().is_empty()
}

pub fn start_due(shared: &Arc<Shared>, sink: &Arc<dyn Sink>) {
    let Ok(list) = Operators::load(&shared.dir) else {
        return;
    };
    let now = super::text::unix_ms();
    for o in list.operators.into_iter().filter(|o| o.enabled) {
        let Ok(sched) = Schedule::parse(&o.schedule) else {
            continue;
        };
        let (_, last_run, _) = state_of(&shared.db, &o.id);
        // First sighting: start counting from now instead of firing at once.
        if last_run == 0 {
            let _ = mark_started(&shared.db, &o.id, now);
            continue;
        }
        let Some(next) = sched.next_after(last_run).filter(|next| *next <= now) else {
            continue;
        };
        // What the user is waiting for comes first; a routine can wait half an hour for it.
        use std::sync::atomic::Ordering::SeqCst;
        let busy =
            shared.active_bg_tasks.load(SeqCst) > 0 || shared.foreground_runs.load(SeqCst) > 0;
        if busy && now - next < 30 * 60 * 1000 {
            continue;
        }
        if !running().lock().unwrap().contains(&o.id) {
            let (shared, sink) = (shared.clone(), sink.clone());
            tokio::spawn(async move {
                if let Err(e) = run_now(shared, sink, o).await {
                    tracing::warn!("operator run failed: {e:#}");
                }
            });
        }
    }
}

/// Everything the Operators page shows.
pub fn status_json(dir: &Path, db: &Db) -> Value {
    let list = Operators::load(dir).unwrap_or_default();
    let busy = running().lock().unwrap().clone();
    let ops: Vec<Value> = list.operators.iter().map(|o| {
        let (state, last_run, runs) = state_of(db, &o.id);
        let next = Schedule::parse(&o.schedule).ok().and_then(|s| s.next_after(if last_run > 0 { last_run } else { super::text::unix_ms() }));
        let history: Vec<Value> = db.with(|c| {
            let mut st = c.prepare("SELECT ts, ms, ok, quiet, output FROM ghost_operator_runs WHERE op_id = ?1 ORDER BY ts DESC LIMIT 10")?;
            let v = st.query_map([&o.id], |r| Ok(json!({ "ts": r.get::<_, i64>(0)?, "ms": r.get::<_, i64>(1)?, "ok": r.get::<_, i64>(2)? != 0,
                "quiet": r.get::<_, i64>(3)? != 0, "output": r.get::<_, String>(4)? })))?.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(v)
        }).unwrap_or_default();
        json!({ "operator": o, "state": state, "last_run": last_run, "runs": runs, "next_run": if o.enabled { next } else { None },
                "running": busy.contains(&o.id), "history": history,
                "schedule_ok": Schedule::parse(&o.schedule).is_ok() })
    }).collect();
    json!({ "operators": ops })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_are_valid_and_off() {
        for o in templates() {
            assert!(!o.enabled, "{} must start off", o.id);
            assert!(Schedule::parse(&o.schedule).is_ok(), "{}", o.id);
        }
    }

    #[test]
    fn schedules() {
        assert!(Schedule::parse("every 30").is_err());
        assert!(Schedule::parse("bad").is_err());
        let every = Schedule::parse("every 600").unwrap();
        assert_eq!(every.next_after(1_000), Some(601_000));
        let cron = Schedule::parse("*/15 * * * *").unwrap();
        let next = cron.next_after(0).unwrap();
        assert!(next > 0 && next <= 15 * 60_000 + 60_000);
    }

    #[test]
    fn state_and_quiet() {
        let (shown, st) = split_state("All good today.\n<state>{\"seen\":[1]}</state>");
        assert_eq!(shown, "All good today.");
        assert_eq!(st.as_deref(), Some("{\"seen\":[1]}"));
        assert_eq!(split_state("no state").1, None);
        assert!(is_quiet("QUIET") && is_quiet(" quiet. ") && !is_quiet("Quiet hours start soon"));
        for said in [
            "QUIT",
            "QUIET — System health is normal. CPU 12%",
            "QUIT — no, QUIET.",
            "**QUIET**",
            "No lasting facts found today.\n\nQUIET",
        ] {
            assert!(is_quiet(said), "{said}");
        }
        assert!(
            !is_quiet("QUITE a lot happened")
                && !is_quiet("Memory is at 95%. Close some programs.")
        );
    }

    #[test]
    fn health_is_decided_by_numbers() {
        assert!(healthy("12|44|| 8\r\n").unwrap().contains("memory 44%"));
        for bad in [
            "95|44||8",
            "12|93||8",
            "12|44|C:|8",
            "12|44||55",
            "",
            "x|y||z",
        ] {
            assert!(healthy(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn store_round_trip() {
        let dir = std::env::temp_dir().join(format!("ghost-ops-{}", uuid::Uuid::new_v4()));
        let mut ops = Operators::load(&dir).unwrap();
        assert_eq!(ops.operators.len(), templates().len());
        let wf_dir = dir.join("workflows");
        let price = |workflow: &str| Operator {
            id: "".into(),
            name: "Price watch".into(),
            description: String::new(),
            enabled: true,
            schedule: "every 3600".into(),
            protocol: "Check the price.".into(),
            speak: false,
            workflow: workflow.into(),
        };
        assert!(
            ops.upsert_in(price("nope"), &wf_dir).is_err(),
            "unknown workflow is refused, not silently replaced"
        );
        assert!(ops.upsert_in(price("vote"), &wf_dir).is_ok());
        assert!(ops
            .upsert_in(
                Operator {
                    id: "x".into(),
                    name: "X".into(),
                    description: String::new(),
                    enabled: true,
                    schedule: "every 5".into(),
                    protocol: "p".into(),
                    speak: false,
                    workflow: "quick".into()
                },
                &wf_dir
            )
            .is_err());
        ops.save(&dir).unwrap();
        let back = Operators::load(&dir).unwrap();
        let pw = back
            .operators
            .iter()
            .find(|o| o.id == "price_watch")
            .unwrap();
        assert_eq!(pw.workflow, "vote", "vote survives save and reload");
        for wf in ["reflexion", "deep_research", "quick"] {
            assert!(super::super::workflow::exists(&wf_dir, wf), "{wf}");
        }
        let db = Db::in_memory().unwrap();
        mark_started(&db, "price_watch", 5).unwrap();
        finish(
            &db,
            "price_watch",
            5,
            10,
            true,
            false,
            "Price is 99",
            Some("last=99"),
        )
        .unwrap();
        assert_eq!(state_of(&db, "price_watch"), ("last=99".into(), 5, 1));
        let s = status_json(&dir, &db);
        let row = s["operators"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["operator"]["id"] == "price_watch")
            .unwrap()
            .clone();
        assert_eq!(row["history"][0]["output"], "Price is 99");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
