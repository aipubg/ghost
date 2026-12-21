//! IPC message handling between the WebView (JavaScript) and Rust.
//!
//! The WebView sends JSON strings via `window.ipc.postMessage(json)`.
//! We parse them here and emit AppEvents.

use crate::agent::gateway::Op;
use crate::AppEvent;
use serde::Deserialize;
use tao::event_loop::EventLoopProxy;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMessage {
    /// User typed or pasted a request into the box
    Submit {
        text: String,
        /// The window's own name for it; steps and answer come back under it
        #[serde(default)]
        id: String,
    },
    /// User clicked "Stop" / cancel
    Cancel,
    /// User changed a setting key
    SetConfig {
        key: String,
        value: serde_json::Value,
    },
    /// Request a screenshot
    RequestScreenshot,
    /// UI is ready
    Ready,
    /// Resize the box
    Resize {
        w: u32,
        h: u32,
    },
    /// The floating window's card size, so the window can fit it
    Fit {
        w: f64,
        h: f64,
    },
    /// Drag started on the grip
    DragStart,
    /// Open a link from an answer in the default browser
    OpenUrl {
        url: String,
    },
    /// Microphone button: start (true) or stop (false) talking
    Talk {
        on: bool,
    },
    /// Composer dictation mic: record speech and type text into the input box
    Dictate {
        on: bool,
    },
    /// Read the model gateway
    GatewayGet,
    /// Switch provider (empty: automatic) and optionally the model
    GatewayUse {
        provider: String,
        #[serde(default)]
        model: Option<String>,
    },
    /// Delete a provider (built-in presets stay deleted until restored)
    GatewayRemove {
        provider: String,
    },
    /// Add a model to a provider's list, or remove one (`remove: true`)
    GatewayModel {
        provider: String,
        model: String,
        #[serde(default)]
        remove: bool,
    },
    /// Bring back deleted built-in providers
    GatewayRestore,
    /// Choose the conversational brain (empty provider: back to Gemini)
    GatewayBrain {
        provider: String,
        #[serde(default)]
        model: Option<String>,
    },
    /// Route a kind of task to a provider (empty provider removes the rule)
    GatewayRoute {
        kind: String,
        provider: String,
        #[serde(default)]
        model: Option<String>,
    },
    /// The user's own tools (Tools page): list, save, delete, switch on/off, try one
    ToolsGet,
    ToolsSave {
        tool: crate::agent::custom_tools::CustomTool,
    },
    ToolsRemove {
        name: String,
    },
    ToolsEnable {
        name: String,
        enabled: bool,
    },
    ToolsTest {
        name: String,
        #[serde(default)]
        args: serde_json::Value,
    },
    /// MCP servers (MCP page): list, add/replace, delete, on/off, reconnect, import, try a tool
    McpGet,
    /// Triggers page: webhooks, Gmail, A2A, routes and standing orders.
    InboundGet,
    InboundSave {
        config: serde_json::Value,
        #[serde(default)]
        secrets: std::collections::HashMap<String, String>,
    },
    InboundTest {
        #[serde(default)]
        source_id: String,
        #[serde(default)]
        text: String,
    },
    GmailConnect,
    /// Skills page: write a new SKILL.md.
    SkillCreate {
        name: String,
        description: String,
        instructions: String,
        #[serde(default)]
        tools: Vec<String>,
    },
    /// Keys page: names in the vault (never values) and removal.
    VaultGet,
    VaultRemove {
        name: String,
    },
    /// Tasks page: the background queue.
    TasksGet,
    TaskCancel {
        id: String,
    },
    /// Run registry and action receipts on the Tasks page.
    RunCancel {
        id: String,
    },
    OrchestrationResume {
        id: String,
    },
    StopAll,
    ActionResolve {
        id: String,
        happened: bool,
    },
    NoticesAck {
        #[serde(default)]
        id: Option<i64>,
    },
    /// Answer a question a paused background task asked.
    QuestionAnswer {
        id: String,
        answer: String,
    },
    /// Human takeover of the mouse and keyboard.
    TakeoverStart,
    TakeoverEnd,
    TakeoverGet,
    /// Settings: show the numbered controls agents read from the app behind Ghost's window.
    GridPreview,
    /// Memory page: facts, playbooks, work style and goals.
    MemoryGet,
    MemoryAdd {
        text: String,
    },
    MemoryForget {
        id: i64,
    },
    PlaybookUpdate {
        id: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        steps: Option<Vec<String>>,
        #[serde(default)]
        notes: Option<String>,
        #[serde(default)]
        pinned: Option<bool>,
        #[serde(default)]
        enabled: Option<bool>,
    },
    PlaybookDelete {
        id: String,
    },
    PlaybookSaveLast {
        #[serde(default)]
        title: Option<String>,
    },
    WorkStyleSave {
        style: crate::agent::playbooks::WorkStyle,
    },
    GoalAdd {
        title: String,
    },
    GoalSet {
        id: String,
        status: String,
    },
    McpSave {
        name: String,
        server: crate::agent::mcp::ServerCfg,
        /// Env / header values to seal in the vault instead of mcp.json
        #[serde(default)]
        secret_env: std::collections::BTreeMap<String, String>,
        #[serde(default)]
        secret_headers: std::collections::BTreeMap<String, String>,
        /// Keep the existing env/header entries not sent again (editing a server)
        #[serde(default)]
        keep_secrets: bool,
    },
    McpRemove {
        name: String,
    },
    McpEnable {
        name: String,
        enabled: bool,
    },
    McpRestart {
        name: String,
    },
    McpImport {
        source: String,
    },
    McpTry {
        server: String,
        tool: String,
        #[serde(default)]
        args: serde_json::Value,
    },
    /// 1-click Plugin Manager & Sandbox controls (OpenClaw-style Dashboard)
    PluginConnect {
        id: String,
        #[serde(default)]
        secrets: std::collections::BTreeMap<String, String>,
        #[serde(default)]
        trust: Option<crate::agent::sandbox::TrustTier>,
        #[serde(default)]
        allow_terminal: Option<bool>,
        #[serde(default)]
        enabled: Option<bool>,
    },
    PluginSetSandbox {
        name: String,
        trust: crate::agent::sandbox::TrustTier,
        #[serde(default)]
        allow_terminal: bool,
        #[serde(default)]
        require_approval_writes: bool,
    },
    McpProbe {
        server: crate::agent::mcp::ServerCfg,
    },
    GithubInstall {
        url: String,
        #[serde(default)]
        mode: Option<String>,
    },
    /// Microphones Windows has, and which one Ghost uses
    MicsGet,
    /// Operators page: list, save, delete, on/off, run now, forget state; Traces page
    OperatorsGet,
    OperatorSave {
        operator: crate::agent::operators::Operator,
    },
    OperatorDelete {
        id: String,
    },
    OperatorEnable {
        id: String,
        enabled: bool,
    },
    OperatorRun {
        id: String,
    },
    OperatorReset {
        id: String,
    },
    OperatorRestore,
    TracesGet,
    /// Real model list of a provider; Home dashboard numbers
    GatewayModels {
        provider: String,
    },
    HomeGet,
    /// Voice brain: personality text (VOICE.md), new session
    VoiceGet,
    VoiceSave {
        persona: String,
    },
    VoiceReset,
    /// Gemini Live real-time session: start, stop
    LiveStart,
    LiveStop,
    LiveMute {
        muted: bool,
    },
    /// Enable/disable low-overhead live screen share
    LiveScreen {
        enabled: bool,
    },
    /// Toggle/launch GhostTab browser automation engine
    GhostTabToggle {
        active: bool,
    },
    /// Multi-slot Gemini Live Online Brain API management (Slots 1..5)
    LiveApiSetSlot {
        slot: usize,
        value: String,
    },
    LiveApiClearSlot {
        slot: usize,
    },
    LiveApiSelectSlot {
        slot: usize,
    },
    /// Custom slash commands
    CommandsGet,
    CommandSave {
        command: crate::agent::commands::Command,
    },
    CommandDelete {
        name: String,
    },
    /// Projects page
    ProjectsGet,
    ProjectSave {
        project: crate::agent::studio::Project,
    },
    ProjectDelete {
        id: String,
    },
    ProjectActivate {
        id: String,
    },
    /// Artifacts page and side panel
    ArtifactsGet,
    ArtifactOpen {
        id: String,
        #[serde(default)]
        version: Option<u32>,
    },
    ArtifactDelete {
        id: String,
    },
    ArtifactExport {
        id: String,
    },
    /// Recent conversations for the chat list
    HistoryGet,
    HistoryDelete {
        id: i64,
    },
    HistoryClear,
    /// Personality (SOUL.md, USER.md), Health page (doctor), file changes (undo)
    PersonaGet,
    PersonaSave {
        soul: String,
        user: String,
    },
    DoctorRun,
    ChangesGet,
    ChangesUndo {
        id: u64,
    },
    /// Add or replace an OpenAI-compatible provider in gateway.json.
    /// `models` is the selected set (first becomes the default); `key`, when
    /// given, is sealed into the vault under the provider id.
    GatewayAdd {
        id: String,
        label: String,
        base_url: String,
        model: String,
        #[serde(default)]
        key_env: String,
        #[serde(default)]
        models: Vec<String>,
        #[serde(default)]
        key: String,
    },
    /// Ask a not-yet-saved endpoint for its real model list, given a typed URL
    /// and key (the Add-a-provider "Fetch models" button). Answers `ghostModels`.
    GatewayProbe {
        base_url: String,
        #[serde(default)]
        key: String,
        #[serde(default)]
        kind: String,
    },
    /// Replace a saved provider's whole model list (bulk select/deselect).
    GatewayModelsSet {
        provider: String,
        models: Vec<String>,
    },
    /// Save an API key into the DPAPI vault (the value goes straight there)
    SetKey {
        name: String,
        value: String,
    },
    /// Show the floating window / the main window
    OpenOverlay,
    OpenApp,
    /// Close (hide) the floating window
    CloseOverlay,
    /// Play audio answer aloud
    Speak {
        text: String,
    },
    /// IPC ping (for health check)
    Ping,
    /// Pick an option on a choice panel
    Choose {
        panel_id: String,
        option_id: String,
    },
    /// Free-text answer to a question the agent asked
    Answer {
        id: String,
        text: String,
    },
    /// Skip a question or a choice: whoever asked goes on without it
    Dismiss {
        id: String,
    },
}

pub fn handle_message(proxy: &EventLoopProxy<AppEvent>, raw: String, from_app: bool) {
    let msg: IpcMessage = match serde_json::from_str(&raw) {
        Ok(m) => m,
        Err(e) => {
            // The body may hold a key or private text: log only its size.
            tracing::warn!("ipc: unreadable message ({} bytes): {e}", raw.len());
            return;
        }
    };

    match msg {
        IpcMessage::Submit { text, id } => {
            let id = if id.trim().is_empty() {
                uuid::Uuid::new_v4().to_string()
            } else {
                id
            };
            proxy.send_event(AppEvent::IpcSubmit { id, text }).ok();
        }
        IpcMessage::Cancel => {
            proxy.send_event(AppEvent::IpcCancel).ok();
        }
        IpcMessage::SetConfig { key, value } => {
            proxy.send_event(AppEvent::IpcSetConfig(key, value)).ok();
        }
        IpcMessage::RequestScreenshot => {
            proxy.send_event(AppEvent::IpcScreenshot).ok();
        }
        IpcMessage::Ready => {
            proxy.send_event(AppEvent::IpcReady(from_app)).ok();
        }
        IpcMessage::Resize { w, h } => {
            proxy.send_event(AppEvent::IpcResize(w, h)).ok();
        }
        IpcMessage::Speak { text } => {
            proxy.send_event(AppEvent::IpcSpeak(text)).ok();
        }
        IpcMessage::Ping => {
            tracing::debug!("ipc ping");
        }
        IpcMessage::Choose {
            panel_id,
            option_id,
        } => {
            proxy
                .send_event(AppEvent::IpcChoose {
                    panel_id,
                    option_id,
                })
                .ok();
        }
        IpcMessage::Answer { id, text } => {
            proxy.send_event(AppEvent::IpcAnswer { id, text }).ok();
        }
        IpcMessage::Dismiss { id } => {
            proxy.send_event(AppEvent::IpcDismiss(id)).ok();
        }
        IpcMessage::Fit { w, h } => {
            if w.is_finite() && h.is_finite() {
                proxy.send_event(AppEvent::IpcFit(w, h)).ok();
            }
        }
        IpcMessage::DragStart => {
            proxy.send_event(AppEvent::IpcDragStart).ok();
        }
        IpcMessage::OpenUrl { url } => {
            proxy.send_event(AppEvent::IpcOpenUrl(url)).ok();
        }
        IpcMessage::Talk { on } => {
            let id = crate::hotkey::HOTKEY_ID_TALK as u32;
            proxy
                .send_event(if on {
                    AppEvent::HotkeyDown(id)
                } else {
                    AppEvent::HotkeyUp(id)
                })
                .ok();
        }
        IpcMessage::Dictate { on } => {
            proxy.send_event(AppEvent::DictateToggle(on)).ok();
        }
        IpcMessage::GatewayGet => {
            proxy.send_event(AppEvent::IpcGateway(None)).ok();
        }
        IpcMessage::GatewayUse { provider, model } => {
            proxy
                .send_event(AppEvent::IpcGateway(Some(Op::Use { provider, model })))
                .ok();
        }
        IpcMessage::GatewayRemove { provider } => {
            proxy
                .send_event(AppEvent::IpcGateway(Some(Op::Remove { provider })))
                .ok();
        }
        IpcMessage::GatewayModel {
            provider,
            model,
            remove,
        } => {
            let op = if remove {
                Op::RemoveModel { provider, model }
            } else {
                Op::AddModel { provider, model }
            };
            proxy.send_event(AppEvent::IpcGateway(Some(op))).ok();
        }
        IpcMessage::GatewayRestore => {
            proxy
                .send_event(AppEvent::IpcGateway(Some(Op::Restore)))
                .ok();
        }
        IpcMessage::GatewayBrain { provider, model } => {
            proxy
                .send_event(AppEvent::IpcGateway(Some(Op::UseBrain { provider, model })))
                .ok();
        }
        IpcMessage::GatewayRoute {
            kind,
            provider,
            model,
        } => {
            proxy
                .send_event(AppEvent::IpcGateway(Some(Op::Route {
                    kind,
                    provider,
                    model,
                })))
                .ok();
        }
        IpcMessage::GatewayAdd {
            id,
            label,
            base_url,
            model,
            key_env,
            models,
            key,
        } => {
            let dir = crate::config::Config::dir();
            let id = id.trim().to_lowercase();
            let ok_id = !id.is_empty()
                && id.len() <= 40
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            let ok_url = base_url.starts_with("http://") || base_url.starts_with("https://");
            // Default model: the explicit one, else the first selected model.
            let default_model = if model.trim().is_empty() {
                models
                    .iter()
                    .map(|m| m.trim())
                    .find(|m| !m.is_empty())
                    .unwrap_or("")
                    .to_owned()
            } else {
                model.trim().to_owned()
            };
            if !ok_id || !ok_url || default_model.is_empty() {
                tracing::warn!("ipc: rejected provider (id, URL or model invalid)");
            } else {
                // Seal a typed key into the vault first, so the provider reads
                // as ready the moment it is saved.
                let has_typed_key = !key.trim().is_empty();
                if has_typed_key {
                    if let Err(e) =
                        crate::agent::vault::set(&crate::config::Config::dir(), &id, key.trim())
                    {
                        tracing::warn!("vault: saving key for {id} failed: {e:#}");
                    }
                }
                let r = crate::agent::gateway::Gateway::load(&dir).and_then(|mut gw| {
                    gw.upsert_openai(
                        &id,
                        label.trim(),
                        base_url.trim(),
                        &default_model,
                        key_env.trim(),
                    );
                    // A pasted key means the provider needs one even without an env var.
                    if has_typed_key {
                        if let Some(p) = gw.providers.iter_mut().find(|p| p.id == id) {
                            p.needs_key = true;
                        }
                    }
                    // Save the selected set as the provider's model list.
                    if !models.is_empty() {
                        gw.set_models(&id, &models)?;
                    }
                    gw.save(&dir)
                });
                if let Err(e) = r {
                    tracing::warn!("gateway: {e:#}");
                }
            }
            proxy.send_event(AppEvent::IpcGateway(None)).ok();
        }
        IpcMessage::GatewayProbe {
            base_url,
            key,
            kind,
        } => {
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let gkind = match kind.trim().to_lowercase().as_str() {
                    "anthropic" => crate::agent::gateway::Kind::Anthropic,
                    _ => crate::agent::gateway::Kind::Openai,
                };
                let key = key.trim().to_owned();
                let key_opt = if key.is_empty() {
                    None
                } else {
                    Some(key.as_str())
                };
                let r = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .and_then(|rt| {
                        rt.block_on(crate::agent::gateway::remote_models_raw(
                            gkind,
                            base_url.trim(),
                            key_opt,
                            "the provider",
                        ))
                    });
                let v = match r {
                    Ok(m) => serde_json::json!({ "provider": "__probe__", "models": m }),
                    Err(e) => {
                        serde_json::json!({ "provider": "__probe__", "error": format!("{e:#}") })
                    }
                };
                proxy
                    .send_event(AppEvent::AppJs(format!("ghostModels({v})")))
                    .ok();
            });
        }
        IpcMessage::GatewayModelsSet { provider, models } => {
            let dir = crate::config::Config::dir();
            if let Err(e) = crate::agent::gateway::Gateway::load(&dir).and_then(|mut gw| {
                gw.set_models(&provider, &models)?;
                gw.save(&dir)
            }) {
                tracing::warn!("gateway: set_models {provider}: {e:#}");
            }
            proxy.send_event(AppEvent::IpcGateway(None)).ok();
        }
        IpcMessage::SetKey { name, value } => {
            let name = name.trim().to_lowercase();
            let valid = !name.is_empty()
                && name.len() <= 40
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !valid || value.trim().is_empty() {
                tracing::warn!("ipc: rejected key save (bad name or empty value)");
            } else if let Err(e) =
                crate::agent::vault::set(&crate::config::Config::dir(), &name, value.trim())
            {
                tracing::warn!("vault: saving {name} failed: {e:#}");
                proxy
                    .send_event(AppEvent::AppJs(format!(
                        "ghostVoice({})",
                        serde_json::json!({ "note": "Key could not be saved. Please try again." })
                    )))
                    .ok();
            } else {
                tracing::info!("vault: saved key {name}");
                let dir = crate::config::Config::dir();
                let is_brain = crate::agent::gateway::Gateway::load(&dir)
                    .ok()
                    .and_then(|gw| gw.brain_provider().map(|p| p.id == name))
                    .unwrap_or(name == "gemini");
                if is_brain {
                    proxy
                        .send_event(AppEvent::IpcSetConfig(
                            "voice_brain".into(),
                            serde_json::json!("auto"),
                        ))
                        .ok();
                    let v = serde_json::json!({
                        "persona": crate::agent::voice::persona(&dir),
                        "ready": crate::agent::voice::key_in(&dir).is_some(),
                        "brain": serde_json::Value::Null,
                        "note": format!("Key saved. Voice brain activated ({name}).")
                    });
                    proxy
                        .send_event(AppEvent::AppJs(format!("ghostVoice({v})")))
                        .ok();
                } else {
                    let v = voice_info(&dir, Some(format!("Key saved for {name}")));
                    proxy
                        .send_event(AppEvent::AppJs(format!("ghostVoice({v})")))
                        .ok();
                }
            }
            proxy.send_event(AppEvent::IpcGateway(None)).ok();
        }
        IpcMessage::ToolsGet => {
            proxy.send_event(AppEvent::AppJs(tools_js(None))).ok();
        }
        IpcMessage::ToolsSave { tool } => {
            let name = tool.name.clone();
            let r = edit_tools(|s| s.upsert(tool));
            proxy
                .send_event(AppEvent::AppJs(tools_js(Some(match r {
                    Ok(()) => format!("Saved {name}"),
                    Err(e) => format!("Not saved: {e}"),
                }))))
                .ok();
        }
        IpcMessage::ToolsRemove { name } => {
            let r = edit_tools(|s| {
                if s.remove(&name) {
                    Ok(())
                } else {
                    anyhow::bail!("no tool {name}")
                }
            });
            proxy
                .send_event(AppEvent::AppJs(tools_js(Some(match r {
                    Ok(()) => format!("Deleted {name}"),
                    Err(e) => e.to_string(),
                }))))
                .ok();
        }
        IpcMessage::ToolsEnable { name, enabled } => {
            let _ = edit_tools(|s| {
                s.set_enabled(&name, enabled);
                Ok(())
            });
            proxy.send_event(AppEvent::AppJs(tools_js(None))).ok();
        }
        IpcMessage::ToolsTest { name, args } => {
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let dir = crate::config::Config::dir();
                let args = if args.is_object() {
                    args
                } else {
                    serde_json::json!({})
                };
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .and_then(|rt| {
                        let tool = crate::agent::custom_tools::Store::load(&dir)?
                            .tools
                            .into_iter()
                            .find(|t| t.name == name)
                            .ok_or_else(|| anyhow::anyhow!("no tool {name}"))?;
                        rt.block_on(crate::agent::custom_tools::run(&tool, &args))
                    });
                let out = match result {
                    Ok(t) => serde_json::json!({ "ok": true, "text": t }),
                    Err(e) => serde_json::json!({ "ok": false, "text": format!("{e:#}") }),
                };
                proxy
                    .send_event(AppEvent::AppJs(format!("ghostToolTest({out})")))
                    .ok();
            });
        }
        IpcMessage::McpGet => {
            proxy.send_event(AppEvent::AppJs(mcp_js(None))).ok();
        }
        IpcMessage::InboundGet => {
            proxy.send_event(AppEvent::AppJs(inbound_js(None))).ok();
        }
        IpcMessage::InboundSave { config, secrets } => {
            let dir = crate::config::Config::dir();
            let note = crate::agent::inbound::save_from_ui(&dir, config, &secrets)
                .unwrap_or_else(|e| format!("Not saved: {e:#}"));
            proxy
                .send_event(AppEvent::AppJs(inbound_js(Some(note))))
                .ok();
        }
        IpcMessage::InboundTest { source_id, text } => {
            let dir = crate::config::Config::dir();
            let note = match crate::agent::inbound::shared() {
                Some(s) => crate::agent::inbound::test_event(&s.db, &dir, &source_id, &text)
                    .unwrap_or_else(|e| format!("Test failed: {e:#}")),
                None => "Ghost's background runner has not started yet.".to_owned(),
            };
            proxy
                .send_event(AppEvent::AppJs(inbound_js(Some(note))))
                .ok();
        }
        IpcMessage::TasksGet => {
            proxy.send_event(AppEvent::AppJs(tasks_js(None))).ok();
        }
        IpcMessage::TaskCancel { id } => {
            let note = with_db(|db| match crate::agent::tasks::cancel(db, &id) {
                Ok(Some(t)) => format!("Cancelled \"{}\".", t.title),
                Ok(None) => "That task was already finished or cancelled.".to_owned(),
                Err(e) => format!("{e:#}"),
            });
            proxy.send_event(AppEvent::AppJs(tasks_js(Some(note)))).ok();
        }
        IpcMessage::RunCancel { id } => {
            let note = if crate::agent::runs::cancel(&id) {
                "Stopping it. Anything it already did stays done.".to_owned()
            } else {
                "That run has already finished.".to_owned()
            };
            proxy.send_event(AppEvent::AppJs(tasks_js(Some(note)))).ok();
        }
        IpcMessage::OrchestrationResume { id } => {
            let Some(shared) = crate::agent::inbound::shared() else {
                proxy
                    .send_event(AppEvent::AppJs(tasks_js(Some(
                        "Agent runtime is not started yet.".into(),
                    ))))
                    .ok();
                return;
            };
            let cfg = crate::config::Config::load().unwrap_or_default();
            let provider = match shared.provider(&cfg) {
                Ok(p) => p,
                Err(e) => {
                    proxy
                        .send_event(AppEvent::AppJs(tasks_js(Some(format!(
                            "No model provider ready: {e:#}"
                        )))))
                        .ok();
                    return;
                }
            };
            let proxy_done = proxy.clone();
            let id_bg = id.clone();
            std::thread::spawn(move || {
                let sink = std::sync::Arc::new(crate::agent::selftest::Recorder::default());
                let ctx = crate::agent::RunCtx {
                    shared: shared.clone(),
                    provider,
                    cfg,
                    sink,
                    cancel: crate::agent::runs::root().child_token(),
                    background: true,
                    request: format!("Resume orchestration {id_bg}"),
                    image: None,
                    memory_ctx: String::new(),
                    activated_skills: std::sync::Mutex::new(Default::default()),
                    usage: std::sync::Mutex::new(Default::default()),
                    trail: std::sync::Mutex::new(Vec::new()),
                    loop_guard: std::sync::Mutex::new(Default::default()),
                };
                let note = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => {
                        match rt.block_on(crate::agent::orchestration::resume(&ctx, &id_bg)) {
                            Ok(o) => format!(
                                "Resumed {id_bg}: {}",
                                crate::agent::text::preview(&o.answer, 140)
                            ),
                            Err(e) => format!("Resume failed ({id_bg}): {e:#}"),
                        }
                    }
                    Err(e) => format!("Runtime error resuming {id_bg}: {e:#}"),
                };
                proxy_done
                    .send_event(AppEvent::AppJs(tasks_js(Some(note))))
                    .ok();
            });
            proxy
                .send_event(AppEvent::AppJs(tasks_js(Some(format!(
                    "Resuming orchestration {id}…"
                )))))
                .ok();
        }
        IpcMessage::StopAll => {
            let n = crate::agent::runs::cancel_all();
            let note = format!("Stopping {n} running job(s). Anything already done stays done.");
            proxy.send_event(AppEvent::AppJs(tasks_js(Some(note)))).ok();
        }
        IpcMessage::ActionResolve { id, happened } => {
            let note = with_db(
                |db| match crate::agent::actions::resolve(db, &id, happened) {
                    Ok(()) => "Noted.".to_owned(),
                    Err(e) => format!("{e:#}"),
                },
            );
            proxy.send_event(AppEvent::AppJs(tasks_js(Some(note)))).ok();
        }
        IpcMessage::NoticesAck { id } => {
            let _ = with_db(|db| {
                let _ = crate::agent::outbox::ack(db, id);
                String::new()
            });
            proxy.send_event(AppEvent::AppJs(tasks_js(None))).ok();
        }
        IpcMessage::QuestionAnswer { id, answer } => {
            let note = with_db(
                |db| match crate::agent::questions::answer(db, &id, &answer) {
                    Ok(_) => "Thanks — the task picks up from where it stopped.".to_owned(),
                    Err(e) => format!("{e:#}"),
                },
            );
            proxy.send_event(AppEvent::AppJs(tasks_js(Some(note)))).ok();
        }
        IpcMessage::TakeoverStart => {
            let s = crate::agent::takeover::start("user", "");
            proxy
                .send_event(AppEvent::AppJs(format!("ghostTakeover({s})")))
                .ok();
        }
        IpcMessage::TakeoverEnd => {
            let s = crate::agent::takeover::end();
            proxy
                .send_event(AppEvent::AppJs(format!("ghostTakeover({s})")))
                .ok();
        }
        IpcMessage::GridPreview => {
            // What agents get from the app behind Ghost's window: its numbered controls (hands.rs).
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let text = crate::agent::hands::run(
                    &serde_json::json!({ "action": "read", "window": "front" }),
                )
                .unwrap_or_else(|e| format!("{e:#}"));
                let js = serde_json::json!({ "text": text, "src": "" });
                proxy
                    .send_event(AppEvent::AppJs(format!("ghostGridPreview({js})")))
                    .ok();
            });
        }
        IpcMessage::TakeoverGet => {
            let s = crate::agent::takeover::status();
            proxy
                .send_event(AppEvent::AppJs(format!("ghostTakeover({s})")))
                .ok();
        }
        IpcMessage::MemoryGet => {
            proxy.send_event(AppEvent::AppJs(memory_js(None))).ok();
        }
        IpcMessage::MemoryAdd { text } => {
            let note = with_db(
                |db| match crate::agent::memory::remember(db, &text, "user") {
                    Ok(true) => "Remembered.".to_owned(),
                    Ok(false) => "Already known, or not something Ghost can store.".to_owned(),
                    Err(e) => format!("Not saved: {e:#}"),
                },
            );
            proxy
                .send_event(AppEvent::AppJs(memory_js(Some(note))))
                .ok();
        }
        IpcMessage::MemoryForget { id } => {
            let note = with_db(|db| match crate::agent::memory::forget_id(db, id) {
                Ok(true) => "Forgotten.".to_owned(),
                Ok(false) => "That fact was already gone.".to_owned(),
                Err(e) => format!("{e:#}"),
            });
            proxy
                .send_event(AppEvent::AppJs(memory_js(Some(note))))
                .ok();
        }
        IpcMessage::PlaybookUpdate {
            id,
            title,
            steps,
            notes,
            pinned,
            enabled,
        } => {
            let edit = crate::agent::playbooks::Edit {
                title,
                steps,
                notes,
                pinned,
                enabled,
            };
            let note = with_db(|db| match crate::agent::playbooks::update(db, &id, edit) {
                Ok(_) => "Playbook updated.".to_owned(),
                Err(e) => format!("{e:#}"),
            });
            proxy
                .send_event(AppEvent::AppJs(memory_js(Some(note))))
                .ok();
        }
        IpcMessage::PlaybookDelete { id } => {
            let note = with_db(|db| match crate::agent::playbooks::delete(db, &id) {
                Ok(_) => "Playbook deleted.".to_owned(),
                Err(e) => format!("{e:#}"),
            });
            proxy
                .send_event(AppEvent::AppJs(memory_js(Some(note))))
                .ok();
        }
        IpcMessage::PlaybookSaveLast { title } => {
            let note =
                with_db(
                    |db| match crate::agent::playbooks::save_last(db, title.as_deref(), "") {
                        Ok(p) => format!(
                            "Saved \"{}\". Ghost will do similar tasks this way.",
                            p.title
                        ),
                        Err(e) => format!("{e:#}"),
                    },
                );
            proxy
                .send_event(AppEvent::AppJs(memory_js(Some(note))))
                .ok();
        }
        IpcMessage::WorkStyleSave { style } => {
            let note = match style.save(&crate::config::Config::dir()) {
                Ok(()) => "Work style saved.".to_owned(),
                Err(e) => format!("{e:#}"),
            };
            proxy
                .send_event(AppEvent::AppJs(memory_js(Some(note))))
                .ok();
        }
        IpcMessage::GoalAdd { title } => {
            let note = with_db(|db| match crate::agent::goals::add(db, &title, "", &[]) {
                Ok(_) => "Goal added.".to_owned(),
                Err(e) => format!("{e:#}"),
            });
            proxy
                .send_event(AppEvent::AppJs(memory_js(Some(note))))
                .ok();
        }
        IpcMessage::GoalSet { id, status } => {
            let note = with_db(|db| {
                match crate::agent::goals::update(db, &id, None, true, Some(status.as_str())) {
                    Ok(_) => "Goal updated.".to_owned(),
                    Err(e) => format!("{e:#}"),
                }
            });
            proxy
                .send_event(AppEvent::AppJs(memory_js(Some(note))))
                .ok();
        }
        IpcMessage::GmailConnect => {
            let dir = crate::config::Config::dir();
            let note = match crate::agent::gmail::begin_auth(&dir) {
                Ok(url) => match crate::winrt_interop::launch_uri(&url) {
                    Ok(()) => "Finish signing in to Google in your browser.".to_owned(),
                    Err(e) => format!("Could not open the browser: {e:#}"),
                },
                Err(e) => format!("{e:#}"),
            };
            proxy
                .send_event(AppEvent::AppJs(inbound_js(Some(note))))
                .ok();
        }
        IpcMessage::SkillCreate {
            name,
            description,
            instructions,
            tools,
        } => {
            let root = crate::config::Config::dir().join("skills");
            let note = match crate::agent::skills::create(
                &root,
                &name,
                &description,
                &instructions,
                &tools,
            ) {
                Ok(file) => {
                    if let Some(shared) = crate::agent::inbound::shared() {
                        shared.invalidate_skills_cache();
                    }
                    format!("Added skill · {}", file.display())
                }
                Err(e) => format!("Not added: {e:#}"),
            };
            proxy.send_event(AppEvent::AppJs(mcp_js(Some(note)))).ok();
        }
        IpcMessage::VaultGet => {
            proxy.send_event(AppEvent::AppJs(vault_js(None))).ok();
        }
        IpcMessage::VaultRemove { name } => {
            let note = match crate::agent::vault::remove(&crate::config::Config::dir(), &name) {
                Ok(true) => format!("Removed {name}"),
                Ok(false) => format!("{name} was not saved"),
                Err(e) => format!("{e:#}"),
            };
            proxy.send_event(AppEvent::AppJs(vault_js(Some(note)))).ok();
        }
        IpcMessage::McpSave {
            name,
            mut server,
            secret_env,
            secret_headers,
            keep_secrets,
        } => {
            let dir = crate::config::Config::dir();
            let r = (|| -> anyhow::Result<()> {
                use crate::agent::mcp::{seal_secrets, McpFile};
                let mut file = McpFile::load(&dir)?;
                if keep_secrets {
                    if let Some(old) = file.servers.get(&name) {
                        for (k, v) in &old.env {
                            server.env.entry(k.clone()).or_insert_with(|| v.clone());
                        }
                        for (k, v) in &old.headers {
                            server.headers.entry(k.clone()).or_insert_with(|| v.clone());
                        }
                    }
                }
                let (mut se, mut sh) = (secret_env, secret_headers);
                seal_secrets(&dir, &name, &mut se)?;
                seal_secrets(&dir, &name, &mut sh)?;
                server.env.extend(se);
                server.headers.extend(sh);
                file.upsert(&name, server)?;
                file.save(&dir)
            })();
            let note = match r {
                Ok(()) => format!("Saved {name} · connecting…"),
                Err(e) => format!("Not saved: {e:#}"),
            };
            crate::agent::mcp::manager().sync();
            proxy.send_event(AppEvent::AppJs(mcp_js(Some(note)))).ok();
        }
        IpcMessage::McpRemove { name } => {
            let dir = crate::config::Config::dir();
            let r = crate::agent::mcp::McpFile::load(&dir).and_then(|mut f| {
                f.servers.remove(&name);
                f.save(&dir)
            });
            crate::agent::mcp::manager().sync();
            proxy
                .send_event(AppEvent::AppJs(mcp_js(Some(match r {
                    Ok(()) => format!("Removed {name}"),
                    Err(e) => format!("{e:#}"),
                }))))
                .ok();
        }
        IpcMessage::McpEnable { name, enabled } => {
            let dir = crate::config::Config::dir();
            let _ = crate::agent::mcp::McpFile::load(&dir).and_then(|mut f| {
                if let Some(s) = f.servers.get_mut(&name) {
                    s.disabled = !enabled;
                }
                f.save(&dir)
            });
            crate::agent::mcp::manager().sync();
            proxy.send_event(AppEvent::AppJs(mcp_js(None))).ok();
        }
        IpcMessage::McpRestart { name } => {
            crate::agent::mcp::manager().restart(&name);
            proxy.send_event(AppEvent::AppJs(mcp_js(None))).ok();
        }
        IpcMessage::McpImport { source } => {
            let dir = crate::config::Config::dir();
            let found = crate::agent::mcp::import_sources()
                .into_iter()
                .find(|(label, _)| *label == source);
            let note = match found {
                None => format!("Unknown source {source}"),
                Some((label, path)) if !path.exists() => {
                    format!("{label} has no MCP config on this PC")
                }
                Some((label, path)) => match crate::agent::mcp::import_from(&dir, &path) {
                    Ok((added, skipped)) if added.is_empty() && skipped.is_empty() => {
                        format!("{label} lists no MCP servers")
                    }
                    Ok((added, skipped)) => format!(
                        "From {label}: added {}{}",
                        if added.is_empty() {
                            "none".into()
                        } else {
                            added.join(", ")
                        },
                        if skipped.is_empty() {
                            String::new()
                        } else {
                            format!(" · skipped {}", skipped.join("; "))
                        }
                    ),
                    Err(e) => format!("Import failed: {e:#}"),
                },
            };
            crate::agent::mcp::manager().sync();
            proxy.send_event(AppEvent::AppJs(mcp_js(Some(note)))).ok();
        }
        IpcMessage::McpTry { server, tool, args } => {
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let args = if args.is_object() {
                    args
                } else {
                    serde_json::json!({})
                };
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let out = match rt {
                    Ok(rt) => match rt
                        .block_on(crate::agent::mcp::manager().call_direct(&server, &tool, args))
                    {
                        Ok(o) => serde_json::json!({ "ok": !o.is_error, "text": o.text }),
                        Err(e) => serde_json::json!({ "ok": false, "text": format!("{e:#}") }),
                    },
                    Err(e) => serde_json::json!({ "ok": false, "text": e.to_string() }),
                };
                proxy
                    .send_event(AppEvent::AppJs(format!("ghostMcpTry({out})")))
                    .ok();
            });
        }
        IpcMessage::PluginConnect {
            id,
            secrets,
            trust,
            allow_terminal,
            enabled,
        } => {
            let dir = crate::config::Config::dir();
            let note = match crate::agent::plugins::connect_preset(
                &dir,
                &id,
                crate::agent::plugins::ConnectInput {
                    secrets,
                    trust,
                    allow_terminal,
                    enabled,
                },
            ) {
                Ok(msg) => {
                    crate::agent::mcp::manager().sync();
                    msg
                }
                Err(e) => format!("{e:#}"),
            };
            proxy.send_event(AppEvent::AppJs(mcp_js(Some(note)))).ok();
        }
        IpcMessage::PluginSetSandbox {
            name,
            trust,
            allow_terminal,
            require_approval_writes,
        } => {
            let dir = crate::config::Config::dir();
            let note = match crate::agent::plugins::set_server_sandbox(
                &dir,
                &name,
                trust,
                allow_terminal,
                require_approval_writes,
            ) {
                Ok(()) => {
                    crate::agent::mcp::manager().sync();
                    format!(
                        "Sandbox updated for {name}: trust={}{}",
                        trust.as_str(),
                        if allow_terminal && trust == crate::agent::sandbox::TrustTier::Trusted {
                            " (terminal allowed)"
                        } else {
                            " (terminal blocked)"
                        }
                    )
                }
                Err(e) => format!("Sandbox update failed: {e:#}"),
            };
            proxy.send_event(AppEvent::AppJs(mcp_js(Some(note)))).ok();
        }
        IpcMessage::McpProbe { server } => {
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let out = match rt {
                    Ok(rt) => {
                        match rt.block_on(crate::agent::mcp::manager().probe_config(server)) {
                            Ok(v) => v,
                            Err(e) => serde_json::json!({ "ok": false, "error": format!("{e:#}") }),
                        }
                    }
                    Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
                };
                proxy
                    .send_event(AppEvent::AppJs(format!("ghostMcpProbe({out})")))
                    .ok();
            });
        }
        IpcMessage::GithubInstall { url, mode } => {
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let dir = crate::config::Config::dir();
                let skills_dir = crate::agent::skills::writable_skills_dir(&dir);
                let m = mode.as_deref().unwrap_or("auto");
                let res = crate::agent::github_setup::install_github_url(
                    &dir,
                    &skills_dir,
                    &url,
                    m,
                    None,
                );
                let payload = match res {
                    Ok(mut v) => {
                        if let Some(shared) = crate::agent::inbound::shared() {
                            shared.invalidate_skills_cache();
                        }
                        crate::agent::mcp::manager().sync();
                        v["ok"] = serde_json::json!(true);
                        if v.get("name").is_none() {
                            v["name"] = serde_json::json!(url
                                .trim_end_matches('/')
                                .rsplit('/')
                                .next()
                                .unwrap_or("repo"));
                        }
                        v
                    }
                    Err(e) => serde_json::json!({ "ok": false, "error": format!("{e:#}") }),
                };
                proxy
                    .send_event(AppEvent::AppJs(format!("ghostGithubInstall({payload})")))
                    .ok();
                proxy.send_event(AppEvent::AppJs(mcp_js(None))).ok();
            });
        }
        IpcMessage::GatewayModels { provider } => {
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let r = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .and_then(|rt| {
                        rt.block_on(crate::agent::gateway::remote_models(
                            &crate::config::Config::dir(),
                            &provider,
                        ))
                    });
                let v = match r {
                    Ok(m) => serde_json::json!({ "provider": provider, "models": m }),
                    Err(e) => {
                        serde_json::json!({ "provider": provider, "error": format!("{e:#}") })
                    }
                };
                proxy
                    .send_event(AppEvent::AppJs(format!("ghostModels({v})")))
                    .ok();
            });
        }
        IpcMessage::MicsGet => {
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let v = crate::audio::list_microphones().unwrap_or_else(
                    |e| serde_json::json!({ "mics": [], "error": format!("{e:#}") }),
                );
                proxy
                    .send_event(AppEvent::AppJs(format!("ghostMics({v})")))
                    .ok();
            });
        }
        IpcMessage::OperatorsGet => {
            proxy.send_event(AppEvent::AppJs(operators_js(None))).ok();
        }
        IpcMessage::OperatorSave { operator } => {
            let name = operator.name.clone();
            let note = match edit_operators(|o| o.upsert(operator)) {
                Ok(()) => format!("Saved {name}"),
                Err(e) => format!("Not saved: {e:#}"),
            };
            proxy
                .send_event(AppEvent::AppJs(operators_js(Some(note))))
                .ok();
        }
        IpcMessage::OperatorDelete { id } => {
            let r = edit_operators(|o| {
                let n = o.operators.len();
                o.operators.retain(|x| x.id != id);
                if n == o.operators.len() {
                    anyhow::bail!("no operator {id}")
                }
                Ok(())
            });
            proxy
                .send_event(AppEvent::AppJs(operators_js(Some(match r {
                    Ok(()) => "Operator deleted".into(),
                    Err(e) => format!("{e:#}"),
                }))))
                .ok();
        }
        IpcMessage::OperatorEnable { id, enabled } => {
            let _ = edit_operators(|o| {
                if let Some(x) = o.operators.iter_mut().find(|x| x.id == id) {
                    x.enabled = enabled;
                }
                Ok(())
            });
            proxy.send_event(AppEvent::AppJs(operators_js(None))).ok();
        }
        IpcMessage::OperatorRun { id } => {
            proxy.send_event(AppEvent::OperatorRun(id)).ok();
            proxy
                .send_event(AppEvent::AppJs(operators_js(Some(
                    "Running now; you'll get a notice when it finishes".into(),
                ))))
                .ok();
        }
        IpcMessage::OperatorReset { id } => {
            let r = crate::agent::db::Db::open(&crate::config::Config::active_db_path())
                .and_then(|db| crate::agent::operators::reset_state(&db, &id));
            proxy
                .send_event(AppEvent::AppJs(operators_js(Some(match r {
                    Ok(()) => "Memory of this operator cleared".into(),
                    Err(e) => format!("{e:#}"),
                }))))
                .ok();
        }
        IpcMessage::OperatorRestore => {
            let r = edit_operators(|o| {
                for t in crate::agent::operators::templates() {
                    if !o.operators.iter().any(|x| x.id == t.id) {
                        o.operators.push(t);
                    }
                }
                Ok(())
            });
            proxy
                .send_event(AppEvent::AppJs(operators_js(Some(match r {
                    Ok(()) => "Built-in operators restored".into(),
                    Err(e) => format!("{e:#}"),
                }))))
                .ok();
        }
        IpcMessage::TracesGet => {
            let v = crate::agent::db::Db::open(&crate::config::Config::active_db_path())
                .map(|db| crate::agent::traces::summary_json(&db, 60))
                .unwrap_or_else(|e| serde_json::json!({ "error": format!("{e:#}") }));
            proxy
                .send_event(AppEvent::AppJs(format!("ghostTraces({v})")))
                .ok();
        }
        IpcMessage::HomeGet => {
            let v = crate::agent::personal::home_json(&crate::config::Config::dir());
            proxy
                .send_event(AppEvent::AppJs(format!("ghostHome({v})")))
                .ok();
        }
        IpcMessage::VoiceGet => {
            let dir = crate::config::Config::dir();
            let v = voice_info(&dir, None);
            proxy
                .send_event(AppEvent::AppJs(format!("ghostVoice({v})")))
                .ok();
        }
        IpcMessage::VoiceSave { persona } => {
            let dir = crate::config::Config::dir();
            let note = match crate::agent::voice::save_persona(&dir, &persona) {
                Ok(()) => "Voice personality saved".to_owned(),
                Err(_) => "Not saved".to_owned(),
            };
            let v = voice_info(&dir, Some(note));
            proxy
                .send_event(AppEvent::AppJs(format!("ghostVoice({v})")))
                .ok();
        }
        IpcMessage::VoiceReset => {
            proxy.send_event(AppEvent::VoiceReset).ok();
        }
        IpcMessage::LiveStart => {
            proxy.send_event(AppEvent::LiveToggle(true)).ok();
        }
        IpcMessage::LiveStop => {
            proxy.send_event(AppEvent::LiveToggle(false)).ok();
        }
        IpcMessage::LiveMute { muted } => {
            proxy.send_event(AppEvent::LiveMute(muted)).ok();
        }
        IpcMessage::LiveScreen { enabled } => {
            proxy.send_event(AppEvent::LiveScreen(enabled)).ok();
        }
        IpcMessage::GhostTabToggle { active } => {
            proxy.send_event(AppEvent::GhostTabToggle(active)).ok();
        }
        IpcMessage::LiveApiSetSlot { slot, value } => {
            proxy
                .send_event(AppEvent::LiveApiSlotOp {
                    op: "set".into(),
                    slot,
                    value,
                })
                .ok();
        }
        IpcMessage::LiveApiClearSlot { slot } => {
            proxy
                .send_event(AppEvent::LiveApiSlotOp {
                    op: "clear".into(),
                    slot,
                    value: String::new(),
                })
                .ok();
        }
        IpcMessage::LiveApiSelectSlot { slot } => {
            proxy
                .send_event(AppEvent::LiveApiSlotOp {
                    op: "select".into(),
                    slot,
                    value: String::new(),
                })
                .ok();
        }
        IpcMessage::CommandsGet => {
            proxy.send_event(AppEvent::AppJs(commands_js(None))).ok();
        }
        IpcMessage::CommandSave { command } => {
            let note = match crate::agent::commands::save(&crate::config::Config::dir(), &command) {
                Ok(()) => format!("Saved /{}", command.name.trim_start_matches('/')),
                Err(e) => format!("Not saved: {e:#}"),
            };
            proxy
                .send_event(AppEvent::AppJs(commands_js(Some(note))))
                .ok();
        }
        IpcMessage::CommandDelete { name } => {
            let note = match crate::agent::commands::delete(&crate::config::Config::dir(), &name) {
                Ok(()) => format!("Deleted /{name}"),
                Err(e) => format!("{e:#}"),
            };
            proxy
                .send_event(AppEvent::AppJs(commands_js(Some(note))))
                .ok();
        }
        IpcMessage::ProjectsGet => {
            proxy.send_event(AppEvent::AppJs(projects_js(None))).ok();
        }
        IpcMessage::ProjectSave { project } => {
            let dir = crate::config::Config::dir();
            let r = crate::agent::studio::Projects::load(&dir).and_then(|mut s| {
                let id = s.upsert(project)?;
                if s.active.is_empty() {
                    s.active = id;
                }
                s.save(&dir)
            });
            proxy
                .send_event(AppEvent::AppJs(projects_js(Some(match r {
                    Ok(()) => "Project saved".into(),
                    Err(e) => format!("Not saved: {e:#}"),
                }))))
                .ok();
        }
        IpcMessage::ProjectDelete { id } => {
            let dir = crate::config::Config::dir();
            let _ = crate::agent::studio::Projects::load(&dir).and_then(|mut s| {
                s.remove(&id);
                s.save(&dir)
            });
            proxy
                .send_event(AppEvent::AppJs(projects_js(Some("Project deleted".into()))))
                .ok();
        }
        IpcMessage::ProjectActivate { id } => {
            let dir = crate::config::Config::dir();
            let r = crate::agent::studio::Projects::load(&dir).and_then(|mut s| {
                s.activate(&id)?;
                s.save(&dir)
            });
            proxy
                .send_event(AppEvent::AppJs(projects_js(
                    r.err().map(|e| format!("{e:#}")),
                )))
                .ok();
        }
        IpcMessage::ArtifactsGet => {
            proxy.send_event(AppEvent::AppJs(artifacts_js(None))).ok();
        }
        IpcMessage::ArtifactOpen { id, version } => {
            let js = match crate::agent::studio::view_json(
                &crate::config::Config::dir(),
                &id,
                version,
            ) {
                Ok(v) => format!("ghostArtifactView({v})"),
                Err(e) => artifacts_js(Some(format!("{e:#}"))),
            };
            proxy.send_event(AppEvent::AppJs(js)).ok();
        }
        IpcMessage::ArtifactDelete { id } => {
            let note = match crate::agent::studio::delete(&crate::config::Config::dir(), &id) {
                Ok(()) => "Deleted (in the Recycle Bin)".into(),
                Err(e) => format!("{e:#}"),
            };
            proxy
                .send_event(AppEvent::AppJs(artifacts_js(Some(note))))
                .ok();
        }
        IpcMessage::ArtifactExport { id } => {
            let note = match crate::agent::studio::export(&crate::config::Config::dir(), &id) {
                Ok(p) => {
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(format!("/select,{}", p.display()))
                        .spawn();
                    format!("Saved to {}", p.display())
                }
                Err(e) => format!("Not saved: {e:#}"),
            };
            proxy
                .send_event(AppEvent::AppJs(artifacts_js(Some(note))))
                .ok();
        }
        IpcMessage::HistoryGet => {
            proxy.send_event(AppEvent::AppJs(history_js())).ok();
        }
        IpcMessage::HistoryDelete { id } => forget_chats(proxy, Some(id)),
        IpcMessage::HistoryClear => forget_chats(proxy, None),
        IpcMessage::PersonaGet => {
            let v = crate::agent::personal::persona_json(&crate::config::Config::dir());
            proxy
                .send_event(AppEvent::AppJs(format!("ghostPersona({v})")))
                .ok();
        }
        IpcMessage::PersonaSave { soul, user } => {
            let dir = crate::config::Config::dir();
            let note = match crate::agent::personal::save_persona(&dir, &soul, &user) {
                Ok(()) => "Saved · used from the next message".to_owned(),
                Err(e) => format!("Not saved: {e:#}"),
            };
            let mut v = crate::agent::personal::persona_json(&dir);
            v["note"] = serde_json::json!(note);
            proxy
                .send_event(AppEvent::AppJs(format!("ghostPersona({v})")))
                .ok();
        }
        IpcMessage::DoctorRun => {
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let checks = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map(|rt| {
                        rt.block_on(crate::agent::personal::doctor(&crate::config::Config::dir()))
                    })
                    .unwrap_or_default();
                proxy
                    .send_event(AppEvent::AppJs(format!(
                        "ghostDoctor({})",
                        serde_json::json!({ "checks": checks })
                    )))
                    .ok();
            });
        }
        IpcMessage::ChangesGet => {
            proxy.send_event(AppEvent::AppJs(changes_js(None))).ok();
        }
        IpcMessage::ChangesUndo { id } => {
            let note =
                match crate::agent::personal::undo(&crate::config::Config::dir(), Some(id), None) {
                    Ok(m) => m,
                    Err(e) => format!("{e:#}"),
                };
            proxy
                .send_event(AppEvent::AppJs(changes_js(Some(note))))
                .ok();
        }
        IpcMessage::OpenOverlay => {
            proxy.send_event(AppEvent::ShowOverlay).ok();
        }
        IpcMessage::CloseOverlay => {
            proxy.send_event(AppEvent::HideOverlay).ok();
        }
        IpcMessage::OpenApp => {
            proxy.send_event(AppEvent::ShowApp).ok();
        }
    }
}

/// Deletes one saved chat, or all of them.
fn forget_chats(proxy: &EventLoopProxy<AppEvent>, id: Option<i64>) {
    let problem = with_db(|db| match crate::agent::memory::forget_turns(db, id) {
        Ok(_) => String::new(),
        Err(e) => format!("✗ Not deleted: {e:#}"),
    });
    if !problem.is_empty() {
        proxy.send_event(AppEvent::AppJs(js_line(&problem))).ok();
    }
    // The brain still has the last exchanges in its head.
    proxy.send_event(AppEvent::VoiceReset).ok();
    proxy.send_event(AppEvent::AppJs(history_js())).ok();
}

pub(crate) fn history_js() -> String {
    let shown = |db: &crate::agent::db::Db| {
        let rows = db.with(|c| {
            let mut st = c.prepare(
                "SELECT id, ts, request, answer, workflow FROM turns ORDER BY ts DESC LIMIT 120",
            )?;
            let v = st
                .query_map([], |r| {
                    Ok(serde_json::json!({
                        "id": r.get::<_, i64>(0)?,
                        "ts": r.get::<_, i64>(1)?,
                        "request": r.get::<_, String>(2)?,
                        "answer": r.get::<_, String>(3)?,
                        "workflow": r.get::<_, String>(4)?,
                    }))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(v)
        });
        serde_json::json!({ "turns": rows.unwrap_or_default(), "presence": crate::agent::memory::presence_summary_json(db) })
    };
    // The database of the running agent, else opened for this.
    let v = match crate::agent::inbound::shared() {
        Some(s) => shown(&s.db),
        None => match crate::agent::db::Db::open(&crate::config::Config::active_db_path()) {
            Ok(db) => shown(&db),
            Err(_) => serde_json::json!({ "turns": [], "presence": {} }),
        },
    };
    js_call("ghostHistory", &[v])
}

fn edit_tools(
    f: impl FnOnce(&mut crate::agent::custom_tools::Store) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let dir = crate::config::Config::dir();
    let mut store = crate::agent::custom_tools::Store::load(&dir)?;
    f(&mut store)?;
    store.save(&dir)
}

/// The voice page's state: brain provider, model, and the tools it may run itself.
fn voice_info(dir: &std::path::Path, note: Option<String>) -> serde_json::Value {
    let cfg = crate::config::Config::load().unwrap_or_default();
    let gw = crate::agent::gateway::Gateway::load(dir).ok();
    let brain = crate::agent::voice::brain(dir).ok();
    let routes = gw.as_ref().map(|g| g.routes.clone()).unwrap_or_default();
    let has_gemini = !crate::agent::gateway::live_api_keys(dir).is_empty();
    let mut v = serde_json::json!({
        "persona": crate::agent::voice::persona(dir),
        "default": crate::agent::voice::DEFAULT_PERSONA,
        "ready": crate::agent::voice::enabled_in(dir, &cfg) || has_gemini,
        "gemini_ready": has_gemini,
        "brain": brain.as_ref().map(|p| p.id.clone()).unwrap_or_default(),
        "label": brain.as_ref().map(|p| p.label.clone()).unwrap_or_default(),
        "model": crate::agent::voice::model(dir, &cfg),
        "routes": routes,
        "tools": crate::agent::voice::FAST_TOOLS,
    });
    if let Some(note) = note {
        v["note"] = serde_json::json!(note);
    }
    v
}

fn edit_operators(
    f: impl FnOnce(&mut crate::agent::operators::Operators) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let dir = crate::config::Config::dir();
    let mut o = crate::agent::operators::Operators::load(&dir)?;
    f(&mut o)?;
    o.save(&dir)
}

fn operators_js(note: Option<String>) -> String {
    let dir = crate::config::Config::dir();
    let mut v = crate::agent::db::Db::open(&crate::config::Config::active_db_path())
        .map(|db| crate::agent::operators::status_json(&dir, &db))
        .unwrap_or_else(|e| serde_json::json!({ "operators": [], "error": format!("{e:#}") }));
    v["note"] = serde_json::json!(note);
    format!("ghostOperators({v})")
}

fn commands_js(note: Option<String>) -> String {
    format!(
        "ghostCommands({})",
        serde_json::json!({ "commands": crate::agent::commands::list(&crate::config::Config::dir()), "note": note })
    )
}

fn projects_js(note: Option<String>) -> String {
    let s = crate::agent::studio::Projects::load(&crate::config::Config::dir()).unwrap_or_default();
    format!(
        "ghostProjects({})",
        serde_json::json!({ "active": s.active, "projects": s.projects, "note": note })
    )
}

fn artifacts_js(note: Option<String>) -> String {
    format!(
        "ghostArtifacts({})",
        serde_json::json!({ "artifacts": crate::agent::studio::list(&crate::config::Config::dir()), "note": note })
    )
}

fn changes_js(note: Option<String>) -> String {
    let mut list = crate::agent::personal::changes(&crate::config::Config::dir());
    list.reverse();
    list.truncate(100);
    format!(
        "ghostChanges({})",
        serde_json::json!({ "changes": list, "note": note })
    )
}

/// `ghostMcp({...})` for the app's Plugins & MCP Dashboard page, with an optional message to show.
pub fn mcp_js(note: Option<String>) -> String {
    let dir = crate::config::Config::dir();
    let mut v = crate::agent::mcp::manager().status_json();
    v["note"] = serde_json::json!(note);
    v["sources"] = serde_json::json!(crate::agent::mcp::import_sources()
        .into_iter()
        .map(|(label, p)| serde_json::json!({ "label": label, "found": p.exists() }))
        .collect::<Vec<_>>());
    let (plugins, plugin_errors) = crate::agent::plugins::catalog_json(&dir, &v);
    v["plugin_errors"] = serde_json::json!(plugin_errors);
    v["plugin_dirs"] = serde_json::json!(crate::agent::plugins::plugin_dirs(&dir)
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>());

    // Load skills metadata from AppData + .agents/skills + bundled exe + dev workspace.
    let skills_list = crate::agent::skills::discover_all(&dir);

    let servers_arr = v["servers"].as_array().cloned().unwrap_or_default();
    let mcp_total = servers_arr.len();
    let mcp_ready = servers_arr
        .iter()
        .filter(|s| s["state"].as_str() == Some("ready"))
        .count();
    let mcp_tools: usize = servers_arr
        .iter()
        .filter(|s| s["state"].as_str() == Some("ready"))
        .map(|s| s["tools"].as_array().map(|a| a.len()).unwrap_or(0))
        .sum();
    let terminal_blocked_count = servers_arr
        .iter()
        .filter(|s| !s["sandbox"]["allowTerminal"].as_bool().unwrap_or(false))
        .count();
    let custom_tools_count = crate::agent::custom_tools::Store::load(&dir)
        .map(|s| s.tools.iter().filter(|t| t.enabled).count())
        .unwrap_or(0);
    let plugins_connected = plugins
        .iter()
        .filter(|p| p["state"].as_str() == Some("ready"))
        .count();

    v["plugins"] = serde_json::json!(plugins);
    v["skills_loaded"] = serde_json::json!(skills_list
        .iter()
        .map(|s| serde_json::json!([
            s.name,
            s.description,
            s.allowed_tools,
            s.trust.as_str(),
            s.tags
        ]))
        .collect::<Vec<_>>());
    v["core_pillars"] = crate::agent::sandbox::core_pillars_json(
        mcp_total,
        mcp_ready,
        mcp_tools,
        mcp_tools + custom_tools_count + 75,
        skills_list.len(),
        crate::agent::plugins::PRESETS.len(),
        plugins_connected,
        terminal_blocked_count,
    );
    format!("ghostMcp({v})")
}

/// Run with the agent database: the live runtime's when it is up, else opened directly.
fn with_db(f: impl FnOnce(&crate::agent::db::Db) -> String) -> String {
    if let Some(s) = crate::agent::inbound::shared() {
        return f(&s.db);
    }
    match crate::agent::db::Db::open(&crate::config::Config::active_db_path()) {
        Ok(db) => f(&db),
        Err(e) => format!("Memory is not available: {e:#}"),
    }
}

/// `ghostVault({...})` for the Keys page: names only, never values.
fn vault_js(note: Option<String>) -> String {
    let dir = crate::config::Config::dir();
    let (names, error) = match crate::agent::vault::names(&dir) {
        Ok(n) => (n, None),
        Err(e) => (Vec::new(), Some(format!("{e:#}"))),
    };
    let note = note.or(error);
    format!(
        "ghostVault({})",
        serde_json::json!({ "names": names, "note": note })
    )
}

/// `ghostTasks({...})` for the Tasks page (internal kinds such as Gmail sync stay hidden).
fn tasks_js(note: Option<String>) -> String {
    let mut list = Vec::new();
    let mut extra = serde_json::json!({});
    let _ = with_db(|db| {
        let unknown: Vec<serde_json::Value> = crate::agent::actions::recent(db, 200)
            .into_iter()
            .filter(|a| a["status"] == "unknown")
            .take(30)
            .collect();
        let orchestrations: Vec<serde_json::Value> =
            crate::agent::orchestration_store::list_recent_runs(db, 12)
                .unwrap_or_default()
                .into_iter()
                .map(|r| {
                    let state_val: serde_json::Value =
                        serde_json::from_str(&r.plan_json).unwrap_or_default();
                    let nodes_obj = state_val["nodes"].as_object();
                    let total = nodes_obj.map(|m| m.len()).unwrap_or(0);
                    let verified = nodes_obj
                        .map(|m| m.values().filter(|n| n["status"] == "verified").count())
                        .unwrap_or(0);
                    let managers_summary: Vec<serde_json::Value> = state_val["managers"]
                        .as_object()
                        .map(|m| m.values().cloned().collect())
                        .unwrap_or_default();
                    let records = crate::agent::orchestration_store::list_agent_records(db, &r.id)
                        .unwrap_or_default();
                    let bus = crate::agent::orchestration_store::list_run_events(db, &r.id, 15)
                        .unwrap_or_default();
                    serde_json::json!({
                        "id": r.id,
                        "objective": r.objective,
                        "status": r.status,
                        "revision": r.revision,
                        "stage": state_val["stage"].as_str().unwrap_or(""),
                        "replans": state_val["replans"].as_u64().unwrap_or(0),
                        "verified": verified,
                        "total": total,
                        "updated_ms": r.updated_ms,
                        "managers": managers_summary,
                        "agents": records,
                        "bus": bus,
                    })
                })
                .collect();
        extra = serde_json::json!({
            "running": crate::agent::runs::live_json(),
            "problems": crate::agent::runs::recent_problems(db, 15),
            "unknown_actions": unknown,
            "actions": crate::agent::actions::recent(db, 40),
            "notices": crate::agent::outbox::recent(db, 30),
            "unread": crate::agent::outbox::unread(db),
            "questions": crate::agent::questions::open(db),
            "drafts": crate::agent::drafts::recent(db, 20),
            "takeover": crate::agent::takeover::status(),
            "orchestrations": orchestrations,
            "resource_locks": crate::agent::coordination::RESOURCE_COORDINATOR.snapshot(),
            "coordinator_metrics": crate::agent::coordination::RESOURCE_COORDINATOR.metrics(),
            "model_pool": crate::agent::core_supervisor::MODEL_POOL.snapshot(),
            "task_events": crate::agent::core_supervisor::EVENT_BUS.recent(40),
            "tool_health": crate::agent::orchestration_tools::tool_health_snapshot(),
            "mutation_quarantine": crate::agent::orchestration_tools::quarantine_reason(),
        });
        String::new()
    });
    let err = with_db(|db| match crate::agent::tasks::list(db, 120) {
        Ok(tasks) => {
            list = tasks
                .into_iter()
                .map(|t| {
                    serde_json::json!({
                        "id": t.id,
                        "kind": t.kind,
                        "title": t.title,
                        "status": t.status,
                        "next": t.next_run_at,
                        "interval": t.interval_secs,
                        "result": t.result.as_deref().map(|r| crate::agent::text::preview(r, 220)).unwrap_or_default(),
                        "error": t.error.as_deref().map(|r| crate::agent::text::preview(r, 220)).unwrap_or_default(),
                    })
                })
                .collect();
            String::new()
        }
        Err(e) => format!("{e:#}"),
    });
    let note = note.or_else(|| (!err.is_empty()).then_some(err));
    extra["tasks"] = serde_json::json!(list);
    extra["note"] = serde_json::json!(note);
    format!("ghostTasks({extra})")
}

/// `ghostMemory({...})` for the Memory page: facts, playbooks, work style and goals.
fn memory_js(note: Option<String>) -> String {
    let dir = crate::config::Config::dir();
    let mut out = serde_json::json!({});
    let err = with_db(|db| {
        out = crate::agent::playbooks::status_json(db, &dir);
        out["facts"] = serde_json::json!(crate::agent::memory::facts(db, 400).unwrap_or_default());
        out["goals"] = serde_json::json!(crate::agent::goals::list(db, true)
            .unwrap_or_default()
            .into_iter()
            .map(|g| serde_json::json!({
                "id": g.id,
                "title": g.title,
                "description": g.description,
                "status": g.status,
                "milestones": g.milestones,
            }))
            .collect::<Vec<_>>());
        String::new()
    });
    if !err.is_empty() {
        out["error"] = serde_json::json!(err);
    }
    out["note"] = serde_json::json!(note);
    format!("ghostMemory({out})")
}

/// `ghostInbound({...})` for the app's Triggers page, with an optional message to show.
fn inbound_js(note: Option<String>) -> String {
    let mut v = crate::agent::inbound::status_json(&crate::config::Config::dir());
    v["note"] = serde_json::json!(note);
    format!("ghostInbound({v})")
}

/// `ghostTools({...})` for the app's Tools page, with an optional message to show.
fn tools_js(note: Option<String>) -> String {
    let mut v = crate::agent::custom_tools::status_json(&crate::config::Config::dir());
    v["note"] = serde_json::json!(note);
    format!("ghostTools({v})")
}

/// The script that calls a function of the window with these values. (JSON escapes whatever
/// could end a string, so no text can turn into code.)
pub fn js_call(function: &str, args: &[serde_json::Value]) -> String {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    format!("{function}({})", args.join(", "))
}

/// A line for the window that belongs to no request of the user's.
pub fn js_line(line: &str) -> String {
    js_call("ghostLine", &[serde_json::json!(line)])
}

/// How the request with this id ended: its answer, or why there is none.
pub fn js_answer(id: &str, ok: bool, text: &str) -> String {
    js_call(
        "ghostAnswer",
        &[serde_json::json!({ "id": id, "ok": ok, "text": text })],
    )
}

/// Build a JS call to update the listening state.
pub fn js_listening(active: bool) -> String {
    if active {
        "ghostListeningStart()".into()
    } else {
        "ghostListeningStop()".into()
    }
}

/// Listening ended without anything to send: drop the empty bubble, show a hint.
pub fn js_listen_cancel(hint: &str) -> String {
    js_call("ghostListenCancel", &[serde_json::json!(hint)])
}

/// Build a JS call to update transcript text (live speech).
pub fn js_transcript(text: &str) -> String {
    js_call("ghostTranscript", &[serde_json::json!(text)])
}

#[cfg(test)]
mod tests {
    use super::{js_answer, js_call, IpcMessage};

    /// The UI's answer, choice and link messages must reach the matching handlers.
    #[test]
    fn ui_question_and_choice_messages_parse() {
        let answer: IpcMessage =
            serde_json::from_str(r#"{"type":"answer","id":"q1","text":"E:\\notes"}"#).unwrap();
        assert!(
            matches!(answer, IpcMessage::Answer { ref id, ref text } if id == "q1" && text == "E:\\notes")
        );
        let choose: IpcMessage =
            serde_json::from_str(r#"{"type":"choose","panel_id":"p1","option_id":"b"}"#).unwrap();
        assert!(
            matches!(choose, IpcMessage::Choose { ref panel_id, ref option_id } if panel_id == "p1" && option_id == "b")
        );
        let link: IpcMessage =
            serde_json::from_str(r#"{"type":"open_url","url":"https://www.hp.com"}"#).unwrap();
        assert!(matches!(link, IpcMessage::OpenUrl { ref url } if url == "https://www.hp.com"));
        let stop: IpcMessage = serde_json::from_str(r#"{"type":"cancel"}"#).unwrap();
        assert!(matches!(stop, IpcMessage::Cancel));
        let sent: IpcMessage =
            serde_json::from_str(r#"{"type":"submit","id":"t1","text":"hello"}"#).unwrap();
        assert!(
            matches!(sent, IpcMessage::Submit { ref id, ref text } if id == "t1" && text == "hello")
        );
        let skipped: IpcMessage = serde_json::from_str(r#"{"type":"dismiss","id":"q1"}"#).unwrap();
        assert!(matches!(skipped, IpcMessage::Dismiss { ref id } if id == "q1"));
    }

    #[test]
    fn text_stays_text_in_a_script() {
        let nasty = "a\"); alert('x'); (\"\n\\";
        let js = js_call(
            "ghostStep",
            &[serde_json::json!("t1"), serde_json::json!(nasty)],
        );
        assert_eq!(js, r#"ghostStep("t1", "a\"); alert('x'); (\"\n\\")"#);
        assert_eq!(
            js_answer("t1", true, "Done"),
            r#"ghostAnswer({"id":"t1","ok":true,"text":"Done"})"#
        );
    }
}
