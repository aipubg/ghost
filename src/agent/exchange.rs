//! One exchange with the user, in the chat or by voice: their words, the answer while it is
//! being written, and the big work that is handed on as a job and reports by itself.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::choice::{Ask, Panel};
use super::provider::Usage;
use super::{
    commands, failover, gateway, goals, memory, outbox, patterns, provider, run_turn, runs,
    step_line, take_in, text, tools, traces, voice, RunCtx, Shared, Sink, TurnOptions, PRIVATE,
};
use crate::config::Config;

/// What the user is told about something they stopped.
pub const STOPPED: &str = "Stopped.";

/// What the user typed, or the sound of what they said (16 kHz, mono).
pub enum Said {
    Text(String),
    Audio(Vec<f32>),
}

/// The jobs handed on so far, until they are done.
pub type Jobs = Arc<Mutex<Vec<JoinHandle<()>>>>;

/// Passes on what one exchange or one job reports, marked with its id, so that the window can
/// show it where it belongs whatever else is going on.
pub struct Marked {
    id: String,
    window: Arc<dyn Sink>,
}

impl Marked {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(id: &str, window: &Arc<dyn Sink>) -> Arc<dyn Sink> {
        Arc::new(Self {
            id: id.to_owned(),
            window: window.clone(),
        })
    }
}

impl Sink for Marked {
    fn line(&self, line: &str) {
        self.window.step(&self.id, line);
    }
    fn choice(&self, p: &Panel) {
        self.window.choice(&Panel {
            from: self.id.clone(),
            ..p.clone()
        });
    }
    fn ask(&self, a: &Ask) {
        self.window.ask(&Ask {
            from: self.id.clone(),
            ..a.clone()
        });
    }
    fn ask_over(&self, id: &str) {
        self.window.ask_over(id);
    }
    fn notify(&self, title: &str, body: &str) {
        self.window.notify(title, body);
    }
    fn artifact(&self, a: &Value) {
        let mut a = a.clone();
        if a.is_object() {
            a["from"] = json!(self.id);
        }
        self.window.artifact(&a);
    }
    fn heard(&self, text: &str) {
        self.window.heard(text);
    }
    /// The answer of a job while it is being written. What it belongs to is known here only.
    fn piece(&self, _id: &str, text: &str) {
        self.window.piece(&self.id, text);
    }
    fn speak(&self, text: &str) {
        self.window.speak(text);
    }
    fn takeover(&self, state: &Value) {
        self.window.takeover(state);
    }
    fn skills_updated(&self) {
        self.window.skills_updated();
    }
}

pub struct Exchange {
    pub id: String,
    pub shared: Arc<Shared>,
    /// Where it is all reported: the window, or the console.
    pub window: Arc<dyn Sink>,
    pub cfg: Config,
    pub cancel: CancellationToken,
    pub history: Arc<voice::History>,
    pub jobs: Jobs,
}

impl Exchange {
    /// Goes through with it. However it goes, the window hears of its end once.
    pub async fn run(self, said: Said) {
        self.shared.foreground_runs.fetch_add(1, Ordering::SeqCst);
        let _foreground = scopeguard::guard((), |_| {
            self.shared.foreground_runs.fetch_sub(1, Ordering::SeqCst);
        });
        let started = Instant::now();
        // What the user typed, or was heard to say.
        let words = Mutex::new(match &said {
            Said::Text(t) => t.trim().to_owned(),
            Said::Audio(_) => String::new(),
        });
        let result = match self.context(&words) {
            Ok(ctx) => {
                let result = tokio::select! {
                    biased;
                    r = self.answer(&ctx, &said, &words) => r,
                    _ = self.cancel.cancelled() => Err(anyhow::anyhow!(STOPPED)),
                };
                let channel = if matches!(said, Said::Text(_)) {
                    "chat"
                } else {
                    "voice"
                };
                self.write_down(
                    &ctx,
                    channel,
                    &words.lock().unwrap(),
                    &result,
                    started.elapsed(),
                );
                result
            }
            Err(e) => Err(e.context("there is no model to answer with")),
        };
        match result {
            Ok(out) => self.window.ended(&self.id, true, &out.reply),
            Err(e) => {
                let why = if self.cancel.is_cancelled() {
                    STOPPED.to_owned()
                } else {
                    tracing::error!("the exchange failed: {e:#}");
                    format!("{e:#}")
                };
                self.history.unfinished(&words.lock().unwrap(), &why);
                self.window.ended(&self.id, false, &why);
            }
        }
    }

    /// What its tools run in.
    fn context(&self, words: &Mutex<String>) -> Result<Arc<RunCtx>> {
        Ok(Arc::new(RunCtx {
            shared: self.shared.clone(),
            // For the small calls of the tools themselves, and for the work that is handed on.
            provider: self.shared.provider_or_brain(&self.cfg)?,
            cfg: self.cfg.clone(),
            sink: Marked::new(&self.id, &self.window),
            cancel: self.cancel.clone(),
            background: false,
            request: words.lock().unwrap().clone(),
            image: None,
            memory_ctx: String::new(),
            activated_skills: Mutex::default(),
            usage: Mutex::default(),
            trail: Mutex::default(),
            loop_guard: Mutex::default(),
        }))
    }

    async fn answer(
        &self,
        ctx: &Arc<RunCtx>,
        said: &Said,
        words: &Mutex<String>,
    ) -> Result<voice::Outcome> {
        let db = &self.shared.db;
        let typed = words.lock().unwrap().clone();
        let request = match said {
            Said::Text(_) => {
                take_in(&self.shared, ctx.sink.as_ref(), "chat", &typed);
                // An attached file (@path) comes along with the words.
                commands::prepare(&self.shared.dir, &typed)
            }
            Said::Audio(_) => String::new(),
        };
        let memory_ctx = memory::cognitive_context_block(db, &typed, false)
            + &patterns::rl_context_hints(db, &typed)
            + &goals::context_block(db).unwrap_or_default();
        let specs = tools::specs(tools::Access::All, ctx);
        let aloud = self.cfg.speak || matches!(said, Said::Audio(_));

        let run_tool =
            |name: String, args: Value| -> Pin<Box<dyn Future<Output = voice::Ran> + Send>> {
                let ctx = ctx.clone();
                Box::pin(async move {
                    ctx.sink.line(&step_line(&name, &args));
                    let done = tools::run(&ctx, &name, &args).await;
                    (done.text, done.image, done.is_error)
                })
            };
        let delegate = |task: String, kind: String, service: String, model: String| {
            let words = words.lock().unwrap().clone();
            self.hand_on(ctx, &words, task, &kind, &service, &model)
        };
        let heard = |t: &str| {
            *words.lock().unwrap() = t.trim().to_owned();
            ctx.sink.heard(t);
            take_in(&self.shared, ctx.sink.as_ref(), "voice", t);
        };
        let reader = Mutex::new(Reader::default());
        let read_out = |next: Option<String>| {
            if let Some(t) = next.filter(|_| aloud) {
                crate::speech::speak(&t, &self.cfg.voice_name, self.cfg.voice_rate);
            }
        };
        let piece = |t: &str| {
            self.window.piece(&self.id, t);
            read_out(reader.lock().unwrap().add(t));
        };
        let usage = |service: &str, model: &str, used: &Usage| {
            let _ =
                memory::record_usage(db, service, model, used.input, used.output, used.cache_read);
            let mut sum = ctx.usage.lock().unwrap();
            sum.input += used.input;
            sum.output += used.output;
            sum.cache_read += used.cache_read;
        };
        let hooks = voice::Hooks {
            run_tool: &run_tool,
            delegate: &delegate,
            heard: &heard,
            piece: &piece,
            usage: &usage,
        };
        let input = match said {
            Said::Text(_) => voice::Input::Text(&request),
            Said::Audio(sound) => voice::Input::Audio(sound),
        };
        let out = voice::turn(
            &self.shared.dir,
            &self.cfg,
            &self.history,
            &memory_ctx,
            input,
            aloud,
            &specs,
            &hooks,
        )
        .await?;
        read_out(reader.lock().unwrap().end());
        Ok(out)
    }

    /// Keeps what came of it, as far as the settings allow.
    fn write_down(
        &self,
        ctx: &RunCtx,
        channel: &str,
        words: &str,
        result: &Result<voice::Outcome>,
        took: Duration,
    ) {
        let db = &self.shared.db;
        let private = !self.cfg.save_chats;
        let words = if words.is_empty() {
            "(spoken request)"
        } else {
            words
        };
        let kept = if private { PRIVATE } else { words };
        let trail = ctx.trail.lock().unwrap().clone();
        let used = ctx.usage.lock().unwrap().clone();
        let ms = took.as_millis() as u64;
        memory::touch_presence(db, if private { "" } else { words });
        let trace = traces::Trace {
            id: 0,
            ts: text::unix_ms(),
            request: text::preview(kept, 200),
            workflow: channel.into(),
            source: "chat".into(),
            ms,
            ok: result.is_ok(),
            error: result
                .as_ref()
                .err()
                .map(|e| format!("{e:#}"))
                .unwrap_or_default(),
            input_tokens: used.input,
            output_tokens: used.output,
            steps: traces::steps(&trail, private),
        };
        if let Err(e) = traces::record(db, &trace) {
            tracing::debug!("trace not saved: {e:#}");
        }
        let Ok(out) = result else {
            // "That's wrong" next is not about the answer before this one.
            patterns::note_reply(db, channel, None);
            return;
        };
        // Work that was handed on is judged, and learned from, when it is done.
        let handed_on = !out.delegated.is_empty();
        let tainted = ctx.loop_guard.lock().unwrap().tainted_by_injection;
        let verified = !handed_on
            && matches!(
                patterns::rl_record_turn(db, kept, &trail, true, tainted, ms),
                Ok(patterns::VerificationLevel::Verified)
            );
        let mut observed = None;
        if !private {
            if let Err(e) =
                memory::record_turn_with_status(db, words, &out.reply, channel, verified)
            {
                tracing::warn!("the exchange was not saved: {e:#}");
            }
            if !handed_on && !tainted {
                let notes = self.shared.memory_vault_dir(&self.cfg);
                let intent = patterns::classify_intent(words);
                let _ = memory::consolidate_turn(
                    db,
                    Some(&notes),
                    words,
                    &out.reply,
                    verified,
                    intent,
                    &trail,
                );
                observed = patterns::observe(db, words, &trail, true).ok().flatten();
            }
        }
        patterns::note_reply(db, channel, observed.as_deref());
    }

    /// Starts big work as a job of the main agent, which goes on when this exchange is over.
    fn hand_on(
        &self,
        ctx: &RunCtx,
        words: &str,
        task: String,
        kind: &str,
        service: &str,
        model: &str,
    ) -> Result<()> {
        if !kind.is_empty() && !gateway::kind_known(kind) {
            bail!("Unknown task workflow: {kind}");
        }
        let shared = self.shared.clone();
        let gw = gateway::Gateway::load(&shared.dir)?;
        // The route the user chose for this kind of work wins over the brain's guess.
        let (service, model) = match gw.route_for(kind).filter(|_| !kind.is_empty()) {
            Some(r) => (r.provider.as_str(), r.model.as_str()),
            None => (service, model),
        };
        let worker = if service.is_empty() {
            ctx.provider.clone()
        } else {
            let p = gw
                .find(service)
                .with_context(|| format!("Provider is not configured: {service}"))?;
            let usual = gw.model_for(p);
            let chosen = if model.is_empty() {
                usual.clone()
            } else {
                model.to_owned()
            };
            if chosen != usual && chosen != p.model && !p.models.contains(&chosen) {
                bail!("Model is not configured for {}: {chosen}", p.label);
            }
            failover::wrap(provider::from_gateway(p, &chosen)?, &shared.dir)
        };
        let request = if matches!(kind, "" | "quick") {
            task.clone()
        } else {
            format!("/{kind} {task}")
        };
        let run = runs::start(
            Some(&shared),
            runs::Start {
                kind: "voice_task",
                title: &task,
                parent: None,
                parent_token: None,
                // Just past the orchestrator's own 45 minutes, which saves its state first.
                deadline: Some(Duration::from_secs(50 * 60)),
            },
        );
        self.window.job_started(&run.id, &task);
        let (window, cfg, history) = (self.window.clone(), self.cfg.clone(), self.history.clone());
        let opts = TurnOptions {
            job_for: Some(words.to_owned()),
            ..TurnOptions::default()
        };
        let job = tokio::spawn(async move {
            let sink = Marked::new(&run.id, &window);
            let turn = run_turn(
                shared.clone(),
                worker,
                sink,
                cfg.clone(),
                &request,
                opts,
                run.token.clone(),
            );
            let result = run.bounded(turn).await;
            let (ok, answer) = match &result {
                Ok(answer) => (true, answer.clone()),
                Err(e) => {
                    let why = format!("{e:#}");
                    // Its time limit stops it too, and says so itself.
                    let stopped = run.token.is_cancelled() && !why.contains("time limit");
                    (false, if stopped { STOPPED.to_owned() } else { why })
                }
            };
            let id = run.id.clone();
            run.finish_with(&result);
            history.worker_result(
                &task,
                &if ok {
                    answer.clone()
                } else {
                    format!("Failed: {answer}")
                },
            );
            window.ended(&id, ok, &answer);
            if !ok && answer == STOPPED {
                return;
            }
            // The user may have turned to something else in the meantime.
            let head = format!(
                "{}: {}",
                if ok { "Done" } else { "Not done" },
                text::preview(&task, 80)
            );
            let body = text::preview(&answer, 220);
            if cfg.save_chats {
                outbox::say(&shared.db, window.as_ref(), "voice_task", &head, &body);
            } else {
                window.notify(&head, &body);
            }
            if ok && cfg.speak {
                window.speak(&text::preview(&answer, 400));
            }
        });
        let mut jobs = self.jobs.lock().unwrap();
        jobs.retain(|j| !j.is_finished());
        jobs.push(job);
        Ok(())
    }
}

/// Cuts an answer that is still being written into what is read out next: its first sentence at
/// once, then more at a time, so that the voice neither waits for the end nor asks for every
/// sentence by itself. Code is left out.
#[derive(Default)]
struct Reader {
    /// Not cut yet.
    rest: String,
    /// Whole sentences that wait to be read out.
    ready: String,
    begun: bool,
    /// `rest` goes on with a line that was cut.
    mid_line: bool,
    in_code: bool,
}

impl Reader {
    fn add(&mut self, piece: &str) -> Option<String> {
        self.rest.push_str(piece);
        while let Some(end) = self.sentence_end() {
            let part: String = self.rest.drain(..end).collect();
            self.take(&part);
        }
        let enough = if self.begun { 160 } else { 1 };
        if self.ready.trim().chars().count() < enough {
            return None;
        }
        self.begun = true;
        Some(std::mem::take(&mut self.ready))
    }

    /// What is left when the answer is complete.
    fn end(&mut self) -> Option<String> {
        let part = std::mem::take(&mut self.rest);
        self.take(&part);
        Some(std::mem::take(&mut self.ready)).filter(|t| !t.trim().is_empty())
    }

    fn sentence_end(&self) -> Option<usize> {
        // A line of code, or one that may begin some, is looked at as a whole.
        let whole_line =
            self.in_code || (!self.mid_line && self.rest.trim_start().starts_with('`'));
        let mut chars = self.rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            let ends = match c {
                '\n' => true,
                _ if whole_line => false,
                '।' => true,
                // Not the point in "3.5", and not the "1." of a list.
                '.' | '!' | '?' => {
                    i >= 12 && chars.peek().is_some_and(|(_, next)| next.is_whitespace())
                }
                _ => false,
            };
            if ends {
                return Some(i + c.len_utf8());
            }
        }
        None
    }

    fn take(&mut self, part: &str) {
        let fence = !self.mid_line && part.trim_start().starts_with("```");
        self.mid_line = !part.is_empty() && !part.ends_with('\n');
        if fence {
            // ```one line``` opens and closes itself.
            self.in_code ^= part.matches("```").count() % 2 == 1;
        } else if !self.in_code {
            self.ready.push_str(part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::db::Db;
    use super::super::selftest::{mock_server, MockServer};
    use super::*;

    /// What is read out when the answer comes in pieces of `size` characters.
    fn read_out(answer: &str, size: usize) -> Vec<String> {
        let mut reader = Reader::default();
        let mut out = Vec::new();
        let chars: Vec<char> = answer.chars().collect();
        for piece in chars.chunks(size) {
            out.extend(reader.add(&piece.iter().collect::<String>()));
        }
        out.extend(reader.end());
        out.iter()
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    }

    #[test]
    fn the_first_sentence_is_read_at_once_and_code_never() {
        let answer = "The file is ready now. Version 3.5 of it is 2.1 MB.\n\n```python\nprint('not this. No!')\n```\nRun it with Python. Bas ho gaya।";
        for size in [1, 4, 7, 500] {
            let said = read_out(answer, size);
            assert_eq!(
                said.join(" "),
                "The file is ready now. Version 3.5 of it is 2.1 MB. Run it with Python. Bas ho gaya।",
                "pieces of {size}"
            );
            assert!(size > 7 || said[0] == "The file is ready now.", "{said:?}");
        }
        let long = "This is one sentence of it. ".repeat(40);
        let said = read_out(&long, 9);
        assert_eq!(said[0], "This is one sentence of it.");
        assert!(
            said[1..].iter().all(|t| t.len() > 100) || said.len() < 10,
            "{said:?}"
        );
        assert!(
            said.len() <= 8,
            "one request for several sentences: {}",
            said.len()
        );
        assert!(read_out("```\ncode\n```", 3).is_empty());
        assert_eq!(read_out("Haan", 2), ["Haan"]);
    }

    #[derive(Default)]
    struct Window(Mutex<Vec<String>>);

    impl Window {
        fn add(&self, what: String) {
            self.0.lock().unwrap().push(what);
        }
        fn seen(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Sink for Window {
        fn line(&self, line: &str) {
            self.add(format!("line {line}"));
        }
        fn ask(&self, a: &Ask) {
            self.add(format!("{} asks {}", a.from, a.question));
        }
        fn choice(&self, p: &Panel) {
            self.add(format!("{} offers {}", p.from, p.title));
        }
        fn ask_over(&self, _id: &str) {
            self.add("no question is open".into());
        }
        fn notify(&self, title: &str, body: &str) {
            self.add(format!("notice {title} | {body}"));
        }
        fn step(&self, id: &str, line: &str) {
            self.add(format!("{id} {line}"));
        }
        fn piece(&self, id: &str, text: &str) {
            self.add(format!("{id} + {text}"));
        }
        fn ended(&self, id: &str, ok: bool, text: &str) {
            self.add(format!("{id} {} {text}", if ok { "ok" } else { "failed" }));
        }
        fn job_started(&self, id: &str, title: &str) {
            self.add(format!("{id} job {title}"));
        }
    }

    /// Ghost with a service of the OpenAI format as its brain.
    async fn ghost(
        answer: impl Fn(usize, &str, &Value) -> (u16, &'static str, String) + Send + Sync + 'static,
    ) -> (Arc<Shared>, Arc<Window>, MockServer) {
        let server = mock_server(answer).await.unwrap();
        let dir = std::env::temp_dir().join(format!("ghost-exchange-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = json!({ "id": "mine", "label": "Mine", "kind": "openai", "base_url": format!("{}/v1", server.url),
            "model": "m1", "needs_key": false });
        let gw = json!({ "active": "mine", "providers": [service], "brain": { "provider": "mine", "model": "m1" } });
        std::fs::write(dir.join("gateway.json"), gw.to_string()).unwrap();
        let shared = Shared::new(Db::in_memory().unwrap(), dir, Config::default(), None);
        (shared, Arc::default(), server)
    }

    fn exchange(shared: &Arc<Shared>, window: &Arc<Window>, save_chats: bool) -> Exchange {
        Exchange {
            id: "t1".into(),
            shared: shared.clone(),
            window: window.clone(),
            cfg: Config {
                speak: false,
                save_chats,
                ..Config::default()
            },
            cancel: CancellationToken::new(),
            history: Arc::default(),
            jobs: Arc::default(),
        }
    }

    fn stream(deltas: &[Value]) -> (u16, &'static str, String) {
        let mut out = String::new();
        for (i, d) in deltas.iter().enumerate() {
            let end = if i + 1 < deltas.len() {
                Value::Null
            } else if d.get("tool_calls").is_some() {
                json!("tool_calls")
            } else {
                json!("stop")
            };
            out.push_str(&format!("data: {}\n\n", json!({ "model": "m1", "choices": [{ "index": 0, "delta": d, "finish_reason": end }] })));
        }
        out.push_str(&format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({ "choices": [], "usage": { "prompt_tokens": 7, "completion_tokens": 5 } })
        ));
        (200, "text/event-stream", out)
    }

    fn call(name: &str, args: Value) -> Value {
        json!({ "tool_calls": [{ "index": 0, "id": "c1", "type": "function", "function": { "name": name, "arguments": args.to_string() } }] })
    }

    fn saved(shared: &Shared) -> Vec<(String, String, String)> {
        let turns = memory::recent_turns(&shared.db, 10, 60_000).unwrap();
        turns
            .into_iter()
            .map(|t| (t.request, t.answer, t.workflow))
            .collect()
    }

    fn traced(shared: &Shared) -> (String, bool, String, u64) {
        let t = traces::recent(&shared.db, 1).unwrap().remove(0);
        (t.request, t.ok, t.error, t.input_tokens)
    }

    #[tokio::test]
    async fn a_typed_exchange_is_shown_as_it_grows_and_kept() {
        let (shared, window, _server) = ghost(|_, _, _| {
            stream(&[
                json!({ "content": "Namaste. " }),
                json!({ "content": "Sab theek." }),
            ])
        })
        .await;
        exchange(&shared, &window, true)
            .run(Said::Text("  kaise ho?  ".into()))
            .await;
        assert_eq!(
            window.seen(),
            [
                "t1 + Namaste. ",
                "t1 + Sab theek.",
                "t1 ok Namaste. Sab theek."
            ]
        );
        assert_eq!(
            saved(&shared),
            [(
                "kaise ho?".to_owned(),
                "Namaste. Sab theek.".to_owned(),
                "chat".to_owned()
            )]
        );
        assert_eq!(
            traced(&shared),
            ("kaise ho?".to_owned(), true, String::new(), 7)
        );
        assert_eq!(shared.foreground_runs.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn nothing_is_written_down_of_a_private_exchange() {
        let (shared, window, _server) =
            ghost(|_, _, _| stream(&[json!({ "content": "It is zebraword." })])).await;
        exchange(&shared, &window, false)
            .run(Said::Text("what is my zebraword?".into()))
            .await;
        assert_eq!(window.seen().last().unwrap(), "t1 ok It is zebraword.");
        assert!(saved(&shared).is_empty());
        assert_eq!(traced(&shared).0, PRIVATE);
    }

    #[tokio::test]
    async fn a_failed_exchange_says_why_and_the_next_one_knows_of_it() {
        let (shared, window, server) = ghost(|n, _, _| match n {
            0 => (
                400,
                "application/json",
                json!({ "error": { "message": "the request has a wrong field" } }).to_string(),
            ),
            _ => stream(&[json!({ "content": "Now it works." })]),
        })
        .await;
        let first = exchange(&shared, &window, true);
        let history = first.history.clone();
        first.run(Said::Text("make a table".into())).await;
        let seen = window.seen();
        assert!(
            seen.len() == 1 && seen[0].starts_with("t1 failed ") && seen[0].contains("wrong field"),
            "{seen:?}"
        );
        assert!(saved(&shared).is_empty());
        assert!(!traced(&shared).1);
        let next = Exchange {
            history,
            ..exchange(&shared, &window, true)
        };
        next.run(Said::Text("try again".into())).await;
        let asked = server.requests.lock().unwrap().last().unwrap().2["messages"].to_string();
        assert!(
            asked.contains("make a table") && asked.contains("Not answered"),
            "{asked}"
        );
    }

    #[tokio::test]
    async fn a_stopped_exchange_ends_once_as_stopped() {
        let (shared, window, _server) = ghost(|_, _, _| {
            std::thread::sleep(Duration::from_millis(300));
            stream(&[json!({ "content": "too late" })])
        })
        .await;
        let ex = exchange(&shared, &window, true);
        let cancel = ex.cancel.clone();
        let running = tokio::spawn(ex.run(Said::Text("write a long story".into())));
        tokio::time::sleep(Duration::from_millis(60)).await;
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(5), running)
            .await
            .expect("it stops at once")
            .unwrap();
        assert_eq!(window.seen(), ["t1 failed Stopped."]);
        assert_eq!(
            traced(&shared),
            (
                "write a long story".to_owned(),
                false,
                STOPPED.to_owned(),
                0
            )
        );
        assert_eq!(shared.foreground_runs.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_question_says_who_asks_and_closes_with_its_run() {
        let (shared, window, _server) = ghost(|_, _, _| stream(&[json!({ "content": "" })])).await;
        let ex = exchange(&shared, &window, true);
        let ctx = ex.context(&Mutex::default()).unwrap();
        let asking = tokio::time::timeout(
            Duration::from_millis(30),
            super::super::ask_user(&ctx, "Which folder?"),
        );
        assert!(asking.await.is_err(), "nobody answers");
        let panel = json!({ "kind": "clarification", "title": "Which one?", "options": [{ "id": "a", "label": "A" }] });
        let panel: Panel = serde_json::from_value(panel).unwrap();
        ctx.cancel.cancel();
        assert_eq!(
            super::super::ask_choice(&ctx, panel, "choice")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            window.seen(),
            [
                "t1 ▸ Waiting for your answer: Which folder?",
                "t1 asks Which folder?",
                "no question is open",
                "t1 ▸ Waiting for your choice",
                "t1 offers Which one?",
                "no question is open",
            ]
        );
    }

    #[tokio::test]
    async fn what_the_user_wants_kept_is_kept() {
        let (shared, window, _server) =
            ghost(|_, _, _| stream(&[json!({ "content": "Theek hai." })])).await;
        exchange(&shared, &window, false)
            .run(Said::Text("Remember that my car is a red Alto".into()))
            .await;
        assert_eq!(
            window.seen()[0],
            "t1 · Saved to memory: my car is a red Alto"
        );
        assert_eq!(window.seen().last().unwrap(), "t1 ok Theek hai.");
    }

    #[tokio::test]
    async fn big_work_goes_on_as_a_job_with_an_id_of_its_own() {
        let (shared, window, server) = ghost(|_, _, body| {
            let asked = body["messages"].to_string();
            if body["stream"] != true {
                // The job itself: the main agent.
                let reply = json!({ "role": "assistant", "content": "The report is written." });
                return (200, "application/json", json!({ "model": "m1", "choices": [{ "message": reply, "finish_reason": "stop" }] }).to_string());
            }
            if asked.contains("tool_call_id") {
                stream(&[json!({ "content": "It is being done." })])
            } else {
                stream(&[call("delegate_task", json!({ "task": "Say that the report is written", "kind": "quick" }))])
            }
        })
        .await;
        let ex = exchange(&shared, &window, true);
        let (jobs, history) = (ex.jobs.clone(), ex.history.clone());
        ex.run(Said::Text("report likho".into())).await;
        let started = std::mem::take(&mut *jobs.lock().unwrap());
        assert_eq!(started.len(), 1);
        for job in started {
            tokio::time::timeout(Duration::from_secs(60), job)
                .await
                .expect("the job ends")
                .unwrap();
        }
        let seen = window.seen();
        let job = seen
            .iter()
            .find_map(|l| l.strip_suffix(" job Say that the report is written"))
            .expect("the window is told of the job")
            .to_owned();
        assert_ne!(job, "t1");
        assert_eq!(
            seen.iter()
                .filter(|l| l.starts_with("t1 ok "))
                .collect::<Vec<_>>(),
            ["t1 ok It is being done."]
        );
        assert_eq!(
            seen.iter()
                .filter(|l| l.starts_with(&format!("{job} ok ")))
                .count(),
            1,
            "{seen:?}"
        );
        assert!(
            seen.iter().any(|l| l.starts_with("notice Done: Say that")),
            "{seen:?}"
        );
        let kept = saved(&shared);
        assert!(
            kept.iter().any(|t| t.0 == "report likho" && t.2 == "chat"),
            "{kept:?}"
        );
        assert!(
            kept.iter()
                .any(|t| t.0 == "Say that the report is written" && t.2 == "job"),
            "{kept:?}"
        );
        // The main agent knows the user's own words, and the brain hears how it went.
        let asked = server
            .requests
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.2["stream"] != true)
            .unwrap()
            .2
            .to_string();
        assert!(
            asked.contains("in their own words: “report likho”"),
            "{asked}"
        );
        let told = format!("{:?}", history.snapshot());
        assert!(
            told.contains("Background task status") && told.contains("The report is written."),
            "{told}"
        );
    }
}
