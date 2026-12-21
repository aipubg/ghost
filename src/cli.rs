//! Console mode: `ghost.exe --ask "..."`, `--tasks`, `--selftest`.

use std::io::{BufRead, Write};
use std::sync::{Arc, OnceLock};

use crate::agent::choice::Panel;
use crate::agent::exchange::Said;
use crate::agent::{self, AgentRuntime, Shared, Sink, TurnOptions};
use crate::config::Config;

const HELP: &str = "Ghost console mode

  ghost.exe --ask \"request\" [--flow quick|research|team|vote|NAME] [--screenshot file.png]
  ghost.exe --tasks          list background tasks and page watches
  ghost.exe --flows          list workflows (built-in and %APPDATA%\\Ghost\\workflows\\*.yaml)
  ghost.exe --set-key NAME   save an API key or social credential encrypted with Windows DPAPI
                             (add --from-clipboard to read a copied key and clear the clipboard)
  ghost.exe --remove-key NAME
  ghost.exe --keys           list saved key names (never their values)
  ghost.exe --serve [PORT]   run Ghost and open its real UI in the browser on localhost (dev mode, default port 8780)
  ghost.exe --doctor         check everything Ghost needs (model, mic, MCP servers, data)
  ghost.exe --voice 'TEXT'   one exchange with the Gemini voice brain, typed instead of spoken
  ghost.exe --voice-wav FILE one exchange from a 16 kHz mono 16-bit PCM WAV file
  ghost.exe --changes        file changes Ghost made, newest first (each can be undone)
  ghost.exe --undo [ID]      undo the newest file change, or change ID
  ghost.exe --gateway        list model providers (gateway.json) and which have a key
  ghost.exe --use PROVIDER [MODEL]
                             switch provider and model, e.g. --use gemini gemini-flash-latest; --use auto resets
  ghost.exe --selftest       run the offline end-to-end checks
  ghost.exe --tool NAME '{json}'
                             run one agent tool directly (diagnostics)
  ghost.exe                  start the overlay (normal mode)

Model gateway: %APPDATA%\\Ghost\\gateway.json lists providers (NVIDIA, OpenAI, Anthropic, Gemini, DeepSeek,
OpenRouter, Grok, Groq, Mistral, Together, or any other service with the OpenAI format).
Save a provider's key with --set-key <provider id>. The provider picked with --use wins over GHOST_PROVIDER.
Optional: GHOST_PROVIDER=<provider id>, GHOST_MODEL=<model id> or <provider id>:<model id>.

Vault key formats for --set-key:
  bluesky    \"handle app-password [pds]\"
  mastodon   \"instance-url token\"
  telegram   \"bot-token chat-id\"
  discord    \"webhook-url\"";

struct ConsoleSink {
    shared: OnceLock<Arc<Shared>>,
}

/// One line typed at the console. None once input has ended (closed, or a pipe
/// that ran dry), so a question loop stops instead of spinning on empty lines.
fn prompt(question: &str) -> Option<String> {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_owned()),
    }
}

impl Sink for ConsoleSink {
    fn line(&self, line: &str) {
        println!("{line}");
    }

    fn choice(&self, panel: &Panel) {
        let Some(shared) = self.shared.get().cloned() else {
            return;
        };
        let panel = panel.clone();
        std::thread::spawn(move || {
            println!("\n  {}", panel.title);
            for (i, o) in panel.options.iter().enumerate() {
                println!("   {}. {}", i + 1, o.label);
                for d in &o.details {
                    println!("      {d}");
                }
                for s in &o.sources {
                    println!("      {} <{}>", s.title, s.url);
                }
            }
            loop {
                let Some(answer) = prompt("  Choose a number: ") else {
                    println!("\n  (no console input: left unanswered)");
                    shared.choices.dismiss(&panel.id);
                    break;
                };
                if let Some(o) = answer
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| panel.options.get(n.wrapping_sub(1)))
                {
                    if let Err(e) = shared.choices.choose(&panel.id, &o.id) {
                        println!("  {e}");
                    }
                    break;
                }
            }
        });
    }

    fn ask(&self, a: &crate::agent::choice::Ask) {
        let Some(shared) = self.shared.get().cloned() else {
            return;
        };
        let a = a.clone();
        std::thread::spawn(move || loop {
            let Some(answer) = prompt(&format!("\n  {}\n  > ", a.question)) else {
                println!("\n  (no console input: left unanswered)");
                shared.asks.dismiss(&a.id);
                break;
            };
            if answer.is_empty() {
                continue;
            }
            if let Err(e) = shared.asks.answer(&a.id, &answer) {
                println!("  {e}");
            }
            break;
        });
    }

    fn notify(&self, title: &str, body: &str) {
        println!("[{title}] {body}");
    }
}

/// Handle console arguments. Returns an exit code, or None to start the overlay.
pub fn try_run() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first()?.as_str();
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    Some(match first {
        "--help" | "-h" | "/?" => {
            println!("{HELP}");
            0
        }
        "--selftest" => selftest(),
        "--gateway" => gateway_list(),
        "--doctor" => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            let checks = rt.block_on(agent::personal::doctor(&Config::dir()));
            print!("{}", agent::personal::doctor_text(&checks));
            i32::from(checks.iter().any(|c| c.level == "fail"))
        }
        "--undo" => match agent::personal::undo(
            &Config::dir(),
            args.get(1).and_then(|a| a.parse().ok()),
            None,
        ) {
            Ok(m) => {
                println!("{m}");
                0
            }
            Err(e) => {
                eprintln!("✗ {e:#}");
                1
            }
        },
        "--voice" | "--voice-wav" => {
            let Some(text) = args.get(1).cloned() else {
                eprintln!("--voice needs what you would say, in quotes");
                return Some(2);
            };
            let cfg = Config::load().unwrap_or_default();
            let dir = Config::dir();
            let brain = agent::voice::brain(&dir).ok();
            if !agent::voice::ready(&dir) {
                match brain {
                    Some(p) if p.needs_key => eprintln!(
                        "✗ no key for the voice brain ({}): ghost.exe --set-key {}",
                        p.label, p.id
                    ),
                    Some(p) => eprintln!(
                        "✗ the voice brain ({}) is not reachable; check it in the Model gateway",
                        p.label
                    ),
                    None => eprintln!(
                        "✗ no voice brain configured: add a provider in the Model gateway"
                    ),
                }
                return Some(1);
            }
            match runtime(&cfg) {
                Ok((rt, _sink)) => {
                    let h = if first == "--voice-wav" {
                        let reader = match hound::WavReader::open(&text) {
                            Ok(r) => r,
                            Err(e) => {
                                eprintln!("Cannot read voice WAV: {e}");
                                return Some(1);
                            }
                        };
                        let spec = reader.spec();
                        if spec.channels != 1
                            || spec.sample_rate != 16_000
                            || spec.bits_per_sample != 16
                            || spec.sample_format != hound::SampleFormat::Int
                        {
                            eprintln!("Voice WAV must be 16 kHz mono 16-bit PCM");
                            return Some(2);
                        }
                        let samples = match reader
                            .into_samples::<i16>()
                            .map(|s| s.map(|v| v as f32 / 32768.0))
                            .collect::<Result<Vec<_>, _>>()
                        {
                            Ok(s) => s,
                            Err(e) => {
                                eprintln!("Invalid voice WAV: {e}");
                                return Some(1);
                            }
                        };
                        if samples.is_empty() {
                            eprintln!("Voice WAV is empty");
                            return Some(2);
                        }
                        rt.exchange("console", Said::Audio(samples), cfg)
                    } else {
                        rt.exchange("console", Said::Text(text), cfg)
                    };
                    rt.wait(h);
                    0
                }
                Err(code) => code,
            }
        }
        "--changes" => {
            println!(
                "{}",
                agent::personal::changes_text(&Config::dir(), None, 30)
            );
            0
        }
        "--use" => match args.get(1) {
            None => {
                eprintln!("--use needs a provider id (see --gateway), or auto");
                2
            }
            Some(id) => gateway_use(id, args.get(2).map(String::as_str)),
        },
        "--tasks" => list_tasks(),
        "--flows" => list_flows(),
        "--keys" => match agent::vault::names(&Config::dir()) {
            Ok(n) if n.is_empty() => {
                println!("No saved keys.");
                0
            }
            Ok(n) => {
                println!("{}", n.join("\n"));
                0
            }
            Err(e) => {
                eprintln!("✗ {e:#}");
                1
            }
        },
        "--set-key" | "--remove-key" => {
            let Some(name) = args.get(1).map(|s| s.to_lowercase()) else {
                eprintln!("{first} needs a name, for example: {first} anthropic");
                return Some(2);
            };
            let result = if first == "--remove-key" {
                agent::vault::remove(&Config::dir(), &name).map(|had| {
                    if had {
                        format!("Removed {name}.")
                    } else {
                        format!("No saved key named {name}.")
                    }
                })
            } else if args.iter().any(|a| a == "--from-clipboard") {
                // ghost.exe is a window app, so a console prompt can lose the user's typing to the shell.
                // Copy the key, then run this: it is read from the clipboard, sealed, and the clipboard is cleared.
                match crate::desktop::clipboard_get() {
                    Ok(text) => {
                        let secret = text.trim().to_owned();
                        if secret.len() < 8
                            || secret.len() > 400
                            || secret.chars().any(char::is_whitespace)
                        {
                            Err(anyhow::anyhow!("the clipboard doesn't hold a key (copy the key first, then run this again)"))
                        } else {
                            let r = agent::vault::set(&Config::dir(), &name, &secret);
                            let _ = crate::desktop::clipboard_set("");
                            r.map(|_| format!("Saved {name} from the clipboard ({} characters) and cleared the clipboard.", secret.chars().count()))
                        }
                    }
                    Err(e) => Err(e),
                }
            } else {
                let secret = prompt(&format!("Paste the {name} API key and press Enter (it is stored encrypted for your Windows account): ")).unwrap_or_default();
                if secret.is_empty() {
                    Err(anyhow::anyhow!("nothing was entered; copy the key and run: ghost.exe --set-key {name} --from-clipboard"))
                } else {
                    agent::vault::set(&Config::dir(), &name, &secret).map(|_| format!("Saved {name}. Ghost will use it when the environment variable isn't set."))
                }
            };
            match result {
                Ok(msg) => {
                    println!("{msg}");
                    0
                }
                Err(e) => {
                    eprintln!("✗ {e:#}");
                    1
                }
            }
        }
        "--tool" => {
            let (Some(name), input) = (
                args.get(1).cloned(),
                args.get(2).cloned().unwrap_or_else(|| "{}".into()),
            ) else {
                eprintln!("--tool needs a tool name");
                return Some(2);
            };
            run_tool(&name, &input)
        }
        "--ask" => {
            let Some(request) = value("--ask") else {
                eprintln!("--ask needs a request in quotes");
                return Some(2);
            };
            ask(
                &agent::commands::prepare(&Config::dir(), &request),
                value("--flow"),
                value("--screenshot"),
            )
        }
        // Dev mode: start the app and also serve its UI on localhost (see devserve.rs).
        "--serve" => return None,
        other if other.starts_with('-') => {
            eprintln!("unknown option {other}\n\n{HELP}");
            2
        }
        _ => return None,
    })
}

fn runtime(cfg: &Config) -> Result<(AgentRuntime, Arc<ConsoleSink>), i32> {
    let sink = Arc::new(ConsoleSink {
        shared: OnceLock::new(),
    });
    match AgentRuntime::new(sink.clone(), cfg.clone()) {
        Ok(rt) => {
            let _ = sink.shared.set(rt.shared.clone());
            Ok((rt, sink))
        }
        Err(e) => {
            eprintln!("✗ {e:#}");
            Err(1)
        }
    }
}

fn gateway_list() -> i32 {
    let dir = Config::dir();
    let gw = match agent::gateway::Gateway::load(&dir) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("✗ {e:#}");
            return 1;
        }
    };
    println!("Active: {}", in_use(&gw));
    for p in &gw.providers {
        println!(
            "{} {:<11} {:<20} {:<42} {}",
            if p.id == gw.active { "▸" } else { " " },
            p.id,
            p.label,
            gw.model_for(p),
            if agent::gateway::ready(&dir, p) {
                "ready"
            } else {
                "no key"
            }
        );
    }
    0
}

/// The provider and model picked on the gateway, in words.
fn in_use(gw: &agent::gateway::Gateway) -> String {
    match gw.find(&gw.active) {
        Some(p) => format!("{} · {}", p.id, gw.model_for(p)),
        None => "automatic (the first provider with a key)".into(),
    }
}

fn gateway_use(id: &str, model: Option<&str>) -> i32 {
    let dir = Config::dir();
    let result = agent::gateway::Gateway::load(&dir).and_then(|mut gw| {
        gw.select(if id == "auto" { "" } else { id }, model)?;
        gw.save(&dir)?;
        Ok(gw)
    });
    match result {
        Ok(gw) => {
            println!("Provider: {}", in_use(&gw));
            0
        }
        Err(e) => {
            eprintln!("✗ {e:#}");
            1
        }
    }
}

/// The short commands `--ask` knows, besides the user's own and the workflows.
enum SlashCommand<'a> {
    /// A model and the request for it.
    Model(&'a str, &'a str),
    /// A skill and the request to use it for.
    Skill(&'a str, &'a str),
    Status,
    Compact,
    Help,
    /// Not one of these: a plain request.
    Pass,
}

fn parse_slash(input: &str) -> SlashCommand<'_> {
    fn first_word(text: &str) -> (&str, &str) {
        let text = text.trim();
        text.split_once(char::is_whitespace)
            .map_or((text, ""), |(word, rest)| (word, rest.trim()))
    }
    let Some(rest) = input.trim().strip_prefix('/') else {
        return SlashCommand::Pass;
    };
    let (cmd, rest) = first_word(rest);
    let (name, request) = first_word(rest);
    match cmd.to_ascii_lowercase().as_str() {
        "model" => SlashCommand::Model(name, request),
        "skill" => SlashCommand::Skill(name, request),
        "status" => SlashCommand::Status,
        "compact" => SlashCommand::Compact,
        "help" => SlashCommand::Help,
        _ => SlashCommand::Pass,
    }
}

/// Does what a short command says. Gives the request that is left to run, or the exit code.
fn handle_slash(request: &str) -> Result<String, i32> {
    let dir = Config::dir();
    match parse_slash(request) {
        SlashCommand::Pass => Ok(request.to_owned()),
        SlashCommand::Help => {
            println!(
                "Slash commands:\n\
                 /model NAME REQUEST  ask this model instead (NAME as --gateway shows it, or provider:model)\n\
                 /skill NAME REQUEST  do the request with this skill\n\
                 /status              show the provider and model in use\n\
                 /compact             delete saved conversation turns older than 7 days\n\
                 /help                show this list\n\
                 Workflows (--flows) and your own commands work too: /research …, /team …"
            );
            Err(0)
        }
        SlashCommand::Model(name, rest) => {
            if rest.is_empty() {
                eprintln!("Say which model and what to ask it, for example: /model gemini:gemini-flash-latest Summarise this page");
                return Err(2);
            }
            let name = agent::gateway::Gateway::load(&dir)
                .map(|gw| gw.full_name(&dir, name))
                .unwrap_or_else(|_| name.to_owned());
            std::env::set_var("GHOST_MODEL", name);
            Ok(rest.to_owned())
        }
        SlashCommand::Skill(name, rest) => {
            let all = agent::skills::discover_all(&dir);
            match agent::skills::find(&all, name) {
                Ok(s) if !rest.is_empty() => {
                    Ok(format!("Use the skill \"{}\" for this: {rest}", s.name))
                }
                Ok(s) => {
                    eprintln!(
                        "Say what to do with it, for example: /skill {} …\n{}",
                        s.name, s.description
                    );
                    Err(2)
                }
                Err(e) => {
                    eprintln!(
                        "✗ {e:#}. Ghost has: {}",
                        all.iter()
                            .map(|s| s.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    Err(2)
                }
            }
        }
        SlashCommand::Status => {
            let cfg = Config::load().unwrap_or_default();
            match agent::provider::select(&cfg) {
                Ok(p) => {
                    println!("Provider: {}  Model: {}", p.name(), p.model());
                    Err(0)
                }
                Err(e) => {
                    println!("✗ {e:#}");
                    Err(1)
                }
            }
        }
        SlashCommand::Compact => {
            let db = match agent::db::Db::open(&Config::active_db_path()) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("✗ {e:#}");
                    return Err(1);
                }
            };
            match agent::memory::prune_turns(&db, 7) {
                Ok(n) => {
                    println!("Deleted {n} saved turns older than 7 days.");
                    Err(0)
                }
                Err(e) => {
                    eprintln!("✗ {e:#}");
                    Err(1)
                }
            }
        }
    }
}

fn ask(request: &str, flow: Option<String>, screenshot: Option<String>) -> i32 {
    let request = match handle_slash(request) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let cfg = Config::load().unwrap_or_default();
    let (rt, _sink) = match runtime(&cfg) {
        Ok(r) => r,
        Err(code) => return code,
    };
    if let Err(e) = rt.block_on(agent::mcp::manager().sync_ready()) {
        eprintln!("MCP discovery warning: {e:#}");
    }
    let opts = TurnOptions {
        screenshot,
        workflow: flow,
        ..TurnOptions::default()
    };
    match rt.run_blocking(&request, cfg, opts) {
        Ok(answer) => {
            println!("✓ {answer}");
            0
        }
        Err(e) => {
            println!("✗ {e:#}");
            1
        }
    }
}

fn list_tasks() -> i32 {
    let cfg = Config::load().unwrap_or_default();
    let (rt, _sink) = match runtime(&cfg) {
        Ok(r) => r,
        Err(code) => return code,
    };
    match agent::tasks::list(&rt.shared.db, 100) {
        Ok(list) if list.is_empty() => println!("No background tasks."),
        Ok(list) => {
            for t in list {
                println!(
                    "{}  {:<8} {:<11} {}{}",
                    &t.id[..8],
                    t.kind,
                    t.status,
                    t.title,
                    t.error.map(|e| format!("  ({e})")).unwrap_or_default()
                );
            }
        }
        Err(e) => {
            eprintln!("✗ {e:#}");
            return 1;
        }
    }
    0
}

/// A provider that refuses, for tool runs that never call a model.
struct NoModel;

#[async_trait::async_trait]
impl agent::provider::Provider for NoModel {
    fn name(&self) -> &str {
        "none"
    }
    async fn complete(
        &self,
        _: &agent::provider::Request<'_>,
    ) -> anyhow::Result<agent::provider::Response> {
        anyhow::bail!("no model is used in --tool mode")
    }
}

fn run_tool(name: &str, input: &str) -> i32 {
    let input: serde_json::Value = match serde_json::from_str(input) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("tool input must be JSON: {e}");
            return 2;
        }
    };
    let cfg = Config::load().unwrap_or_default();
    let (rt, sink) = match runtime(&cfg) {
        Ok(r) => r,
        Err(code) => return code,
    };
    if name.starts_with("mcp_") {
        if let Err(e) = rt.block_on(agent::mcp::manager().sync_ready()) {
            eprintln!("MCP discovery failed: {e:#}");
            return 1;
        }
    }
    let ctx = agent::RunCtx {
        shared: rt.shared.clone(),
        provider: Arc::new(NoModel),
        cfg,
        sink,
        cancel: tokio_util::sync::CancellationToken::new(),
        background: false,
        request: String::new(),
        image: None,
        memory_ctx: String::new(),
        activated_skills: Default::default(),
        usage: Default::default(),
        trail: Default::default(),
        loop_guard: Default::default(),
    };
    let out = rt.block_on(agent::tools::run(&ctx, name, &input));
    println!("{}", out.text);
    if let Some(img) = out.image {
        println!(
            "[image: {}, {} base64 characters]",
            img.media_type,
            img.data_b64.len()
        );
    }
    i32::from(out.is_error)
}

fn list_flows() -> i32 {
    let dir = Config::dir().join("workflows");
    let mut names: Vec<String> = agent::workflow::BUILTIN
        .iter()
        .map(|(n, _)| n.to_string())
        .collect();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if matches!(p.extension().and_then(|x| x.to_str()), Some("yaml" | "yml")) {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    if !names.iter().any(|n| n == stem) {
                        names.push(stem.to_owned());
                    }
                }
            }
        }
    }
    let mut failed = 0;
    for name in names {
        match agent::workflow::load(&dir, &name) {
            Ok(wf) => println!(
                "  {:<10} {} ({} steps)",
                name,
                wf.description,
                wf.nodes.len()
            ),
            Err(e) => {
                failed += 1;
                println!("  {:<10} INVALID: {e:#}", name);
            }
        }
    }
    println!("\nUse one with a prefix such as \"/team build ...\" or \"/flow NAME task\".");
    i32::from(failed > 0)
}

fn selftest() -> i32 {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("✗ {e}");
            return 1;
        }
    };
    let cfg = Config::load().unwrap_or_default();
    match agent::provider::select(&cfg) {
        Ok(p) => println!(
            "Model provider for real requests: {} · {}",
            p.name(),
            p.model()
        ),
        Err(e) => println!("Model provider for real requests: none ({e})"),
    }
    println!("Running offline end-to-end checks (no network, no API key needed)\n");
    let mut failed = 0;
    for (name, run) in agent::selftest::scenarios() {
        match rt.block_on(run()) {
            Ok(()) => println!("  PASS  {name}"),
            Err(e) => {
                failed += 1;
                println!("  FAIL  {name}: {e:#}");
            }
        }
    }
    println!(
        "\n{} passed, {failed} failed",
        agent::selftest::scenarios().len() - failed
    );
    i32::from(failed > 0)
}
