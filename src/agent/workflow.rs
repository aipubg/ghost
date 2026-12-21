//! Declarative multi-agent workflows (GhostFlow 2.0 graph DNA).
//!
//! A workflow is a graph of nodes (agent, literal, passthrough, loop_counter,
//! loop_timer, vote, human, subgraph) joined by edges with keyword/regex
//! conditions and optional payload processors. Nodes that become ready together
//! run concurrently. Agent nodes can be `dynamic`: `map` runs once per item of
//! their input, `tree` reduces the items in groups until one result remains.
//! Every node's latest output is kept on a blackboard that later agent nodes
//! can read through `context`.

use anyhow::{bail, Context, Result};
use futures::future::BoxFuture;
use futures::StreamExt;
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Instant;

use super::provider::Effort;
use super::tools::Access;
use super::{AgentSpec, RunCtx};

#[derive(Debug, Clone, Deserialize)]
pub struct Workflow {
    pub id: String,
    #[serde(default)]
    pub description: String,
    pub start: Vec<String>,
    pub end: String,
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default = "default_max_steps")]
    pub max_steps: usize,
}

fn default_max_steps() -> usize {
    40
}

#[derive(Debug, Clone, Deserialize)]
pub struct Node {
    pub id: String,
    #[serde(flatten)]
    pub kind: NodeKind,
    #[serde(default)]
    pub wait_for: Join,
    /// Earlier nodes whose latest output this agent should see.
    #[serde(default)]
    pub context: Vec<String>,
    /// GhostFlow dynamic execution for agent nodes (map / tree).
    #[serde(default)]
    pub dynamic: Option<Dynamic>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Dynamic {
    #[serde(rename = "type")]
    pub mode: DynMode,
    #[serde(default)]
    pub split: Split,
    #[serde(default = "default_parallel")]
    pub max_parallel: usize,
    #[serde(default = "default_group")]
    pub group_size: usize,
    #[serde(default = "default_items")]
    pub max_items: usize,
}

fn default_parallel() -> usize {
    6
}
fn default_group() -> usize {
    3
}
fn default_items() -> usize {
    12
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum DynMode {
    Map,
    Tree,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Split {
    /// Numbered or bulleted lines (falls back to every non-empty line).
    #[default]
    Lines,
    /// Each incoming message is one item.
    Message,
    /// A JSON array.
    Json,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeKind {
    Agent {
        role: String,
        #[serde(default)]
        tools: Access,
        #[serde(default)]
        reflect: bool,
        #[serde(default)]
        effort: Option<String>,
        #[serde(default)]
        model: ModelChoice,
    },
    Literal {
        content: String,
    },
    Passthrough,
    LoopCounter {
        max_iterations: u32,
    },
    /// Like loop_counter, but exhausts once `seconds` have passed since its first pass.
    LoopTimer {
        seconds: u64,
    },
    Vote,
    /// Ask the user a free-text question; `{input}` is replaced by the incoming text.
    Human {
        prompt: String,
    },
    /// Run another workflow (built-in or user YAML) on the incoming text.
    Subgraph {
        workflow: String,
    },
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ModelChoice {
    #[default]
    Quick,
    Agent,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Join {
    #[default]
    Any,
    All,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Continue,
    Exhausted,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub when: Option<Phase>,
    #[serde(default)]
    pub condition: Condition,
    /// Transform the payload on its way along this edge.
    #[serde(default)]
    pub process: Option<Processor>,
}

/// GhostFlow RegexEdgePayloadProcessor: keep only what the pattern matches.
#[derive(Debug, Clone, Deserialize)]
pub struct Processor {
    pub regex: String,
    /// Capture group to keep; whole match when absent.
    #[serde(default)]
    pub group: Option<usize>,
    /// Keep every match (one per line) instead of the first.
    #[serde(default)]
    pub multiple: bool,
    /// `{match}` is replaced by each extracted value.
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub on_no_match: NoMatch,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum NoMatch {
    /// Pass the payload through unchanged.
    #[default]
    Keep,
    /// Don't deliver anything along this edge.
    Drop,
}

impl Processor {
    fn compile(&self) -> Result<Regex> {
        RegexBuilder::new(&self.regex)
            .case_insensitive(!self.case_sensitive)
            .multi_line(true)
            .build()
            .with_context(|| format!("bad processor regex {:?}", self.regex))
    }

    /// None means: deliver nothing.
    pub fn apply(&self, text: &str) -> Option<String> {
        let Ok(re) = self.compile() else {
            return Some(text.to_owned());
        };
        let mut values: Vec<String> = Vec::new();
        for caps in re.captures_iter(text) {
            let m = match self.group {
                Some(g) => caps.get(g),
                None => caps.get(0),
            };
            if let Some(m) = m {
                let v = m.as_str().to_owned();
                values.push(match &self.template {
                    Some(t) => t.replace("{match}", &v),
                    None => v,
                });
            }
            if !self.multiple && !values.is_empty() {
                break;
            }
        }
        if values.is_empty() {
            return match self.on_no_match {
                NoMatch::Keep => Some(text.to_owned()),
                NoMatch::Drop => None,
            };
        }
        Some(values.join("\n"))
    }
}

/// GhostFlow keyword condition: any `none` hit → false; any `any`/`regex` hit →
/// true; if `any` or `regex` were given and none hit → false; otherwise true.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Condition {
    #[serde(default)]
    pub any: Vec<String>,
    #[serde(default)]
    pub none: Vec<String>,
    #[serde(default)]
    pub regex: Vec<String>,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub negate: bool,
}

impl Condition {
    fn compile(&self) -> Result<Vec<Regex>> {
        self.regex
            .iter()
            .map(|p| {
                RegexBuilder::new(p)
                    .case_insensitive(!self.case_sensitive)
                    .build()
                    .with_context(|| format!("bad regex {p:?}"))
            })
            .collect()
    }

    pub fn eval(&self, text: &str) -> bool {
        let fold = |s: &str| {
            if self.case_sensitive {
                s.to_owned()
            } else {
                s.to_lowercase()
            }
        };
        let hay = fold(text);
        let result = if self
            .none
            .iter()
            .any(|k| !k.is_empty() && hay.contains(&fold(k)))
        {
            false
        } else if self
            .any
            .iter()
            .any(|k| !k.is_empty() && hay.contains(&fold(k)))
        {
            true
        } else if self
            .compile()
            .map(|rs| rs.iter().any(|r| r.is_match(text)))
            .unwrap_or(false)
        {
            true
        } else {
            self.any.is_empty() && self.regex.is_empty()
        };
        result != self.negate
    }
}

impl Workflow {
    pub fn parse(yaml: &str) -> Result<Self> {
        let wf: Workflow = serde_yaml::from_str(yaml).context("workflow YAML is invalid")?;
        wf.validate()?;
        Ok(wf)
    }

    pub fn validate(&self) -> Result<()> {
        let mut ids = HashSet::new();
        for n in &self.nodes {
            if !ids.insert(n.id.as_str()) {
                bail!("duplicate node id {:?}", n.id);
            }
            if let NodeKind::LoopCounter { max_iterations: 0 } = n.kind {
                bail!("loop_counter {:?} needs max_iterations >= 1", n.id);
            }
            if let NodeKind::LoopTimer { seconds: 0 } = n.kind {
                bail!("loop_timer {:?} needs seconds >= 1", n.id);
            }
            if let NodeKind::Subgraph { workflow } = &n.kind {
                if !valid_name(workflow) {
                    bail!(
                        "subgraph {:?}: workflow names use letters, digits, - and _",
                        n.id
                    );
                }
            }
            if let Some(d) = &n.dynamic {
                if !matches!(n.kind, NodeKind::Agent { .. }) {
                    bail!("node {:?}: `dynamic` is only valid on agent nodes", n.id);
                }
                if d.max_parallel == 0 || d.max_items == 0 || d.group_size < 2 {
                    bail!("node {:?}: dynamic needs max_parallel >= 1, max_items >= 1, group_size >= 2", n.id);
                }
            }
            if let NodeKind::Agent {
                effort: Some(e), ..
            } = &n.kind
            {
                if Effort::parse(e).is_none() {
                    bail!("node {:?}: effort must be low, medium or high", n.id);
                }
            }
        }
        let known = |id: &str| ids.contains(id);
        if self.start.is_empty() {
            bail!("workflow needs at least one start node");
        }
        for s in self.start.iter().chain(std::iter::once(&self.end)) {
            if !known(s) {
                bail!("unknown node {s:?} in start/end");
            }
        }
        for n in &self.nodes {
            for c in &n.context {
                if !known(c) {
                    bail!("node {:?} reads unknown context node {c:?}", n.id);
                }
            }
        }
        for e in &self.edges {
            if !known(&e.from) || !known(&e.to) {
                bail!("edge {} -> {} references an unknown node", e.from, e.to);
            }
            e.condition.compile()?;
            if let Some(p) = &e.process {
                p.compile()?;
            }
            if e.when.is_some()
                && !matches!(
                    self.node(&e.from).map(|n| &n.kind),
                    Some(NodeKind::LoopCounter { .. } | NodeKind::LoopTimer { .. })
                )
            {
                bail!("edge {} -> {}: `when` is only valid on edges leaving a loop_counter or loop_timer", e.from, e.to);
            }
        }
        if self.max_steps == 0 {
            bail!("max_steps must be at least 1");
        }
        Ok(())
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub answer: String,
    pub trace: Vec<String>,
    pub reached_end: bool,
}

const MAX_SUBGRAPH_DEPTH: usize = 3;

/// Run a workflow to its end node (or until nothing is left to run).
pub async fn execute(wf: &Workflow, ctx: &RunCtx) -> Result<Outcome> {
    execute_with(wf, ctx, &ctx.request, 0).await
}

fn execute_with<'a>(
    wf: &'a Workflow,
    ctx: &'a RunCtx,
    request: &'a str,
    depth: usize,
) -> BoxFuture<'a, Result<Outcome>> {
    Box::pin(run_graph(wf, ctx, request, depth))
}

async fn run_graph(wf: &Workflow, ctx: &RunCtx, request: &str, depth: usize) -> Result<Outcome> {
    let mut incoming: HashMap<&str, HashSet<&str>> = HashMap::new();
    for e in &wf.edges {
        incoming
            .entry(e.to.as_str())
            .or_default()
            .insert(e.from.as_str());
    }
    let mut inbox: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut blackboard: HashMap<String, String> = HashMap::new();
    let counters: Mutex<HashMap<String, u32>> = Mutex::new(HashMap::new());
    let timers: Mutex<HashMap<String, Instant>> = Mutex::new(HashMap::new());
    let mut ready: Vec<String> = Vec::new();
    for s in &wf.start {
        inbox
            .entry(s.clone())
            .or_default()
            .push(("user".into(), request.to_owned()));
        if !ready.contains(s) {
            ready.push(s.clone());
        }
    }
    let mut steps = 0usize;
    let mut trace = Vec::new();
    let mut last: Option<String> = None;
    let mut first_wave = true;

    while !ready.is_empty() {
        steps += ready.len();
        if steps > wf.max_steps {
            bail!(
                "workflow {:?} stopped after {} steps (max_steps)",
                wf.id,
                wf.max_steps
            );
        }
        if ctx.cancel.is_cancelled() {
            bail!("stopped by the user");
        }
        let jobs: Vec<(String, Vec<(String, String)>)> = ready
            .drain(..)
            .map(|id| {
                let inputs = inbox.remove(&id).unwrap_or_default();
                (id, inputs)
            })
            .collect();
        let attach_image = std::mem::replace(&mut first_wave, false) && depth == 0;
        let state = NodeState {
            request,
            depth,
            blackboard: &blackboard,
            counters: &counters,
            timers: &timers,
            attach_image,
        };
        let results = futures::future::join_all(
            jobs.iter()
                .map(|(id, inputs)| run_node(wf, ctx, id, inputs, &state)),
        )
        .await;

        let mut next: Vec<String> = Vec::new();
        for ((id, _), result) in jobs.iter().zip(results) {
            let (output, phase) = result.with_context(|| format!("step {id:?} failed"))?;
            trace.push(id.clone());
            blackboard.insert(id.clone(), output.clone());
            if *id == wf.end {
                return Ok(Outcome {
                    answer: output,
                    trace,
                    reached_end: true,
                });
            }
            for e in wf.edges.iter().filter(|e| e.from == *id) {
                if e.when.is_some() && e.when != phase {
                    continue;
                }
                if !e.condition.eval(&output) {
                    continue;
                }
                let payload = match &e.process {
                    Some(p) => match p.apply(&output) {
                        Some(t) => t,
                        None => continue,
                    },
                    None => output.clone(),
                };
                let queue = inbox.entry(e.to.clone()).or_default();
                queue.push((id.clone(), payload));
                let join = wf.node(&e.to).map(|n| n.wait_for).unwrap_or_default();
                let satisfied = match join {
                    Join::Any => true,
                    Join::All => {
                        let have: HashSet<&str> =
                            queue.iter().map(|(from, _)| from.as_str()).collect();
                        incoming
                            .get(e.to.as_str())
                            .map(|need| need.is_subset(&have))
                            .unwrap_or(true)
                    }
                };
                if satisfied && !next.contains(&e.to) {
                    next.push(e.to.clone());
                }
            }
            last = Some(output);
        }
        ready = next;
    }
    Ok(Outcome {
        answer: last.unwrap_or_default(),
        trace,
        reached_end: false,
    })
}

struct NodeState<'a> {
    request: &'a str,
    depth: usize,
    blackboard: &'a HashMap<String, String>,
    counters: &'a Mutex<HashMap<String, u32>>,
    timers: &'a Mutex<HashMap<String, Instant>>,
    attach_image: bool,
}

async fn run_node(
    wf: &Workflow,
    ctx: &RunCtx,
    id: &str,
    inputs: &[(String, String)],
    st: &NodeState<'_>,
) -> Result<(String, Option<Phase>)> {
    let node = wf.node(id).with_context(|| format!("unknown node {id}"))?;
    let joined = join_inputs(inputs);
    let from_user = inputs.len() == 1 && inputs[0].0 == "user";
    match &node.kind {
        NodeKind::Literal { content } => Ok((content.replace("{input}", &joined), None)),
        NodeKind::Passthrough => Ok((joined, None)),
        NodeKind::LoopCounter { max_iterations } => {
            let mut c = st.counters.lock().unwrap();
            let n = c.entry(id.to_owned()).or_insert(0);
            *n += 1;
            let phase = if *n >= *max_iterations {
                *n = 0;
                Phase::Exhausted
            } else {
                Phase::Continue
            };
            Ok((joined, Some(phase)))
        }
        NodeKind::LoopTimer { seconds } => {
            let mut t = st.timers.lock().unwrap();
            let started = *t.entry(id.to_owned()).or_insert_with(Instant::now);
            let phase = if started.elapsed().as_secs() >= *seconds {
                t.remove(id);
                Phase::Exhausted
            } else {
                Phase::Continue
            };
            Ok((joined, Some(phase)))
        }
        NodeKind::Vote => Ok((tally(inputs), None)),
        NodeKind::Human { prompt } => {
            let question = prompt.replace("{input}", &joined);
            Ok((super::ask_user(ctx, &question).await?, None))
        }
        NodeKind::Subgraph { workflow } => {
            if st.depth >= MAX_SUBGRAPH_DEPTH {
                bail!("subgraphs nest more than {MAX_SUBGRAPH_DEPTH} deep");
            }
            let sub = load(&ctx.shared.workflows_dir(), workflow)?;
            ctx.sink.line(&format!("▸ Subgraph: {}", sub.id));
            let task = if from_user {
                st.request.to_owned()
            } else {
                format!("## Original request\n{}\n\n{joined}", st.request)
            };
            let out = execute_with(&sub, ctx, &task, st.depth + 1).await?;
            Ok((out.answer, None))
        }
        NodeKind::Agent {
            role,
            tools,
            reflect,
            effort,
            model,
        } => {
            let input_texts: HashSet<&str> = inputs.iter().map(|(_, t)| t.as_str()).collect();
            let context = node
                .context
                .iter()
                .filter_map(|c| st.blackboard.get(c).map(|t| (c, t)))
                .filter(|(_, t)| !input_texts.contains(t.as_str()))
                .map(|(c, t)| format!("## Output of the {} step\n{t}\n", label(c)))
                .collect::<Vec<_>>()
                .join("\n");
            let base = AgentBase {
                role,
                access: *tools,
                effort: effort.as_deref().and_then(Effort::parse),
                reflect: *reflect,
                agent_model: *model == ModelChoice::Agent,
                context,
                attach_image: st.attach_image,
            };
            let items = node
                .dynamic
                .as_ref()
                .map(|d| split_items(d, inputs, &joined))
                .unwrap_or_default();
            match &node.dynamic {
                Some(d) if items.len() > 1 => {
                    let out = match d.mode {
                        DynMode::Map => {
                            map_items(ctx, id, st.request, &items, d.max_parallel, &base).await?
                        }
                        DynMode::Tree => tree_reduce(ctx, id, st.request, items, d, &base).await?,
                    };
                    Ok((out, None))
                }
                _ => {
                    let input = if from_user {
                        st.request.to_owned()
                    } else {
                        format!("## Original request\n{}\n\n{joined}", st.request)
                    };
                    Ok((super::agent_turn(ctx, base.spec(id, input)).await?, None))
                }
            }
        }
    }
}

struct AgentBase<'a> {
    role: &'a str,
    access: Access,
    effort: Option<Effort>,
    reflect: bool,
    agent_model: bool,
    context: String,
    attach_image: bool,
}

impl AgentBase<'_> {
    fn spec<'b>(&'b self, node_id: &'b str, input: String) -> AgentSpec<'b> {
        AgentSpec {
            node_id,
            role: self.role,
            access: self.access,
            effort: self.effort,
            reflect: self.reflect,
            agent_model: self.agent_model,
            input,
            context: self.context.clone(),
            attach_image: self.attach_image,
        }
    }
}

/// Items for a dynamic node, capped at `max_items`.
pub fn split_items(d: &Dynamic, inputs: &[(String, String)], joined: &str) -> Vec<String> {
    let mut items: Vec<String> = match d.split {
        Split::Message => inputs
            .iter()
            .map(|(_, t)| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .collect(),
        Split::Json => {
            let start = joined.find('[');
            let end = joined.rfind(']');
            match (start, end) {
                (Some(s), Some(e)) if e > s => {
                    serde_json::from_str::<Vec<serde_json::Value>>(&joined[s..=e])
                        .map(|v| {
                            v.into_iter()
                                .map(|x| {
                                    x.as_str()
                                        .map(str::to_owned)
                                        .unwrap_or_else(|| x.to_string())
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                }
                _ => vec![],
            }
        }
        Split::Lines => {
            let list = Regex::new(r"^\s*(?:\d+[.)]|[-*•])\s+(.+)$").expect("list regex");
            let listed: Vec<String> = joined
                .lines()
                .filter_map(|l| list.captures(l).map(|c| c[1].trim().to_owned()))
                .collect();
            if listed.is_empty() {
                joined
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect()
            } else {
                listed
            }
        }
    };
    items.retain(|i| !i.is_empty());
    items.truncate(d.max_items);
    items
}

async fn map_items(
    ctx: &RunCtx,
    id: &str,
    request: &str,
    items: &[String],
    max_parallel: usize,
    base: &AgentBase<'_>,
) -> Result<String> {
    let n = items.len();
    ctx.sink
        .line(&format!("▸ {}: {n} items in parallel", label(id)));
    let labels: Vec<String> = (1..=n).map(|k| format!("{id} {k}/{n}")).collect();
    let mut runs = Vec::with_capacity(n);
    for (k, item) in items.iter().enumerate() {
        let input = format!(
            "## Original request\n{request}\n\n## Your item ({} of {n})\n{item}",
            k + 1
        );
        runs.push(super::agent_turn(ctx, base.spec(&labels[k], input)));
    }
    let outputs: Vec<Result<String>> = futures::stream::iter(runs)
        .buffered(max_parallel)
        .collect()
        .await;
    let mut out = String::new();
    for (k, (item, r)) in items.iter().zip(outputs).enumerate() {
        out.push_str(&format!(
            "## Item {}: {}\n{}\n\n",
            k + 1,
            super::text::preview(item, 80),
            r?.trim()
        ));
    }
    Ok(out.trim_end().to_owned())
}

async fn tree_reduce(
    ctx: &RunCtx,
    id: &str,
    request: &str,
    mut level: Vec<String>,
    d: &Dynamic,
    base: &AgentBase<'_>,
) -> Result<String> {
    let mut round = 0;
    while level.len() > 1 {
        round += 1;
        let groups: Vec<Vec<String>> = level.chunks(d.group_size).map(|c| c.to_vec()).collect();
        ctx.sink.line(&format!(
            "▸ {}: round {round}, {} parts into {}",
            label(id),
            level.len(),
            groups.len()
        ));
        let labels: Vec<String> = (1..=groups.len())
            .map(|k| format!("{id} r{round}.{k}"))
            .collect();
        let mut runs = Vec::with_capacity(groups.len());
        for (k, g) in groups.iter().enumerate() {
            let parts = g
                .iter()
                .enumerate()
                .map(|(i, p)| format!("### Part {}\n{p}", i + 1))
                .collect::<Vec<_>>()
                .join("\n\n");
            let input = format!(
                "## Original request\n{request}\n\n## Combine these {} parts into one\n{parts}",
                g.len()
            );
            runs.push(super::agent_turn(ctx, base.spec(&labels[k], input)));
        }
        let outs: Vec<Result<String>> = futures::stream::iter(runs)
            .buffered(d.max_parallel)
            .collect()
            .await;
        level = outs.into_iter().collect::<Result<Vec<_>>>()?;
    }
    Ok(level.pop().unwrap_or_default())
}

fn join_inputs(inputs: &[(String, String)]) -> String {
    match inputs {
        [] => String::new(),
        [(_, only)] => only.clone(),
        many => many
            .iter()
            .map(|(from, t)| format!("## From the {} step\n{t}", label(from)))
            .collect::<Vec<_>>()
            .join("\n\n"),
    }
}

pub fn label(id: &str) -> String {
    id.replace('_', " ")
}

/// Majority vote over the first line of each input (GhostFlow majority voting).
pub fn tally(inputs: &[(String, String)]) -> String {
    let key = |t: &str| {
        let first = t
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        super::text::normalize(first.trim_matches(|c: char| !c.is_alphanumeric()))
    };
    let mut counts: Vec<(String, usize, &str)> = Vec::new();
    for (_, t) in inputs {
        let k = key(t);
        match counts.iter_mut().find(|(ck, _, _)| *ck == k) {
            Some(entry) => entry.1 += 1,
            None => counts.push((k, 1, t)),
        }
    }
    let mut best: Option<&(String, usize, &str)> = None;
    for c in &counts {
        if best.map_or(true, |b| c.1 > b.1) {
            best = Some(c);
        }
    }
    let Some(best) = best else {
        return String::new();
    };
    let total = inputs.len();
    let verdict = if best.1 * 2 > total {
        "Majority"
    } else {
        "No majority; plurality"
    };
    format!(
        "{}\n\n({verdict}: {} of {total} independent answers agreed.)",
        best.2.trim(),
        best.1
    )
}

// ── Built-in workflows ───────────────────────────────────────────────────────

pub const QUICK: &str = r#"
id: quick
description: One assistant with every tool.
start: [assistant]
end: assistant
nodes:
  - id: assistant
    type: agent
    role: Do the user's task directly and completely using tools. For multi-step requests, execute every step in order without asking which step to start with; verify state after acting and only ask ask_user_choice when blocked by a missing secret, login, or genuine ambiguity.
"#;

pub const RESEARCH: &str = r#"
id: research
description: Web research with cited sources and a self-review pass.
start: [researcher]
end: researcher
nodes:
  - id: researcher
    type: agent
    tools: read
    reflect: true
    model: agent
    role: >-
      You are a careful researcher. Use web_search, then open the most relevant pages with fetch_url.
      Answer with the key findings first. Cite every factual claim as [n] and list the sources
      (title and URL) at the end. Say plainly what you could not verify.
"#;

pub const TEAM: &str = r#"
id: team
description: Planner, researcher, builder and reviewer with a revision loop (GhostFlow roles).
start: [planner]
end: finalizer
max_steps: 24
nodes:
  - id: planner
    type: agent
    tools: none
    model: agent
    role: >-
      You are the planner. Restate the goal in one line, then write a numbered plan of at most six
      steps and the acceptance criteria. Do not do the work yourself.
  - id: researcher
    type: agent
    tools: read
    model: agent
    context: [planner]
    role: >-
      You are the researcher. Gather only the facts the plan needs (files, web pages, memory) and
      report them with their paths or URLs. If nothing needs research, say so in one line.
  - id: builder
    type: agent
    tools: all
    model: agent
    context: [planner, researcher, reviewer]
    role: >-
      You are the builder. Produce the deliverable the plan describes. If reviewer feedback is
      present, fix every point it raises. Output the complete deliverable, not a description of it.
  - id: reviewer
    type: agent
    tools: read
    model: agent
    context: [planner]
    role: >-
      You are the reviewer. Check the builder's latest output against the plan's acceptance criteria.
      Your first line must be exactly "VERDICT: APPROVED" or "VERDICT: REVISE". After REVISE, list each
      concrete problem.
  - id: revision_gate
    type: loop_counter
    max_iterations: 3
  - id: finalizer
    type: agent
    tools: none
    context: [planner, builder, reviewer]
    role: >-
      You write the final reply to the user. Present the builder's latest deliverable clearly. If the
      reviewer still listed open problems, state them honestly at the end.
edges:
  - { from: planner, to: researcher }
  - { from: researcher, to: builder }
  - { from: builder, to: reviewer }
  - { from: reviewer, to: revision_gate, condition: { regex: ['(?m)^\s*VERDICT:\s*REVISE'] } }
  - { from: reviewer, to: finalizer, condition: { regex: ['(?m)^\s*VERDICT:\s*REVISE'], negate: true } }
  - { from: revision_gate, to: builder, when: continue }
  - { from: revision_gate, to: finalizer, when: exhausted }
"#;

pub const VOTE: &str = r#"
id: vote
description: Three independent answers; the majority wins.
start: [skeptic, analyst, expert]
end: tally
nodes:
  - id: skeptic
    type: agent
    tools: read
    role: Answer independently as a skeptic who checks assumptions. First line - your final answer only, as short as possible. Then at most two lines of reasoning.
  - id: analyst
    type: agent
    tools: read
    role: Answer independently by reasoning from first principles. First line - your final answer only, as short as possible. Then at most two lines of reasoning.
  - id: expert
    type: agent
    tools: read
    role: Answer independently as a practical domain expert. First line - your final answer only, as short as possible. Then at most two lines of reasoning.
  - id: tally
    type: vote
    wait_for: all
edges:
  - { from: skeptic, to: tally }
  - { from: analyst, to: tally }
  - { from: expert, to: tally }
"#;

/// ghost_flow_v1: the software company (CEO, CTO, programmer, code review, testing).
pub const SOFTWARE: &str = r#"
id: software
description: GhostFlow's software company - CEO, CTO, programmer, code-review and test loops.
start: [ceo]
end: manual
max_steps: 44
nodes:
  - id: ceo
    type: agent
    tools: none
    model: agent
    role: >-
      You are the Chief Executive Officer. Turn the request into a short product brief: what the software
      must do, who uses it, and 3 to 6 concrete acceptance criteria. Choose the form (CLI, script, web page, app).
  - id: cto
    type: agent
    tools: read
    model: agent
    context: [ceo]
    role: >-
      You are the Chief Technology Officer. Pick the language and libraries (prefer what is already installed),
      list the files to create with one line each, and the commands to run it. No code yet.
  - id: programmer
    type: agent
    tools: all
    model: agent
    context: [ceo, cto, code_reviewer, tester]
    role: >-
      You are the programmer. Write the complete code for every file the CTO listed and save each one with
      write_file in one project folder (use ask_user if no folder is known). If reviewer or tester feedback is
      present, fix every point. Reply with the file list and what changed.
  - id: code_reviewer
    type: agent
    tools: read
    model: agent
    context: [ceo, cto]
    role: >-
      You are the code reviewer. Read the files the programmer wrote (read_lines, search_files). Your first line
      must be exactly "VERDICT: APPROVED" or "VERDICT: REVISE", followed by the concrete problems.
  - id: review_gate
    type: loop_counter
    max_iterations: 3
  - id: tester
    type: agent
    tools: all
    model: agent
    context: [ceo, cto, programmer]
    role: >-
      You are the software test engineer. Run the program or its tests (run_shell or run_python) and check the acceptance criteria. Your first line must be exactly "VERDICT: PASS" or
      "VERDICT: FAIL", followed by the evidence (commands, output, errors).
  - id: test_gate
    type: loop_counter
    max_iterations: 3
  - id: manual
    type: agent
    tools: none
    context: [ceo, cto, programmer, code_reviewer, tester]
    role: >-
      You write the final reply: where the files are, how to run the software, what was tested and the result,
      and any problems that are still open.
edges:
  - { from: ceo, to: cto }
  - { from: cto, to: programmer }
  - { from: programmer, to: code_reviewer }
  - { from: code_reviewer, to: review_gate, condition: { regex: ['(?m)^\s*VERDICT:\s*REVISE'] } }
  - { from: code_reviewer, to: tester, condition: { regex: ['(?m)^\s*VERDICT:\s*REVISE'], negate: true } }
  - { from: review_gate, to: programmer, when: continue }
  - { from: review_gate, to: tester, when: exhausted }
  - { from: tester, to: test_gate, condition: { regex: ['(?m)^\s*VERDICT:\s*FAIL'] } }
  - { from: tester, to: manual, condition: { regex: ['(?m)^\s*VERDICT:\s*FAIL'], negate: true } }
  - { from: test_gate, to: programmer, when: continue }
  - { from: test_gate, to: manual, when: exhausted }
"#;

/// GhostFlow reflexion_product: actor, evaluator and self-reflection loop.
pub const REFLEXION: &str = r#"
id: reflexion
description: Actor, evaluator and self-reflection loop (Reflexion) until the work passes.
start: [actor]
end: final
max_steps: 20
nodes:
  - id: actor
    type: agent
    tools: all
    model: agent
    context: [evaluator, reflector]
    role: >-
      You are the actor. Do the task. If an evaluation and lessons from earlier attempts are present, apply the
      lessons and produce an improved, complete attempt.
  - id: evaluator
    type: agent
    tools: read
    model: agent
    role: >-
      You are the evaluator. Judge the actor's latest attempt strictly against the request. Your first line must be
      exactly "VERDICT: PASS" or "VERDICT: RETRY", followed by a score out of 10 and the specific shortcomings.
  - id: retry_gate
    type: loop_counter
    max_iterations: 3
  - id: reflector
    type: agent
    tools: none
    model: agent
    context: [actor]
    role: >-
      You are the self-reflection step. From the evaluation, write 2 to 4 short, general lessons the actor must
      apply next time: what went wrong and what to do instead. Do not make a new attempt.
  - id: final
    type: agent
    tools: none
    context: [actor, evaluator]
    role: Present the actor's latest attempt to the user as the final answer. Mention any shortcomings the evaluator still listed.
edges:
  - { from: actor, to: evaluator }
  - { from: evaluator, to: retry_gate, condition: { regex: ['(?m)^\s*VERDICT:\s*RETRY'] } }
  - { from: evaluator, to: final, condition: { regex: ['(?m)^\s*VERDICT:\s*RETRY'], negate: true } }
  - { from: retry_gate, to: reflector, when: continue }
  - { from: retry_gate, to: final, when: exhausted }
  - { from: reflector, to: actor }
"#;

/// GhostFlow deep_research_v1: plan, parallel investigation (dynamic map), report page, review.
pub const DEEP_RESEARCH: &str = r#"
id: deep_research
description: Plan sub-questions, research them in parallel, write a sourced report page, then review it.
start: [planner]
end: editor
max_steps: 20
nodes:
  - id: planner
    type: agent
    tools: none
    model: agent
    role: >-
      You are the research planner. Rewrite the request as a precise research goal, then list 3 to 6 independent
      sub-questions, one per line, each starting with "1.", "2." and so on.
  - id: investigator
    type: agent
    tools: read
    model: agent
    dynamic: { type: map, split: lines, max_parallel: 4, max_items: 6 }
    role: >-
      You are an investigator. Answer only your item, using web_search and fetch_url. Report the findings with [n]
      citations and list the sources (title and URL). Say what you could not verify.
  - id: writer
    type: agent
    tools: read
    model: agent
    context: [planner, investigator]
    role: >-
      You are the report writer. Combine the investigators' findings into a structured report: a summary first,
      one section per theme, and a numbered source list. Save it with page_write_section to a page named after the
      topic (one call per section), then return the full report text and the page name.
  - id: quality_reviewer
    type: agent
    tools: read
    model: agent
    context: [planner, investigator]
    role: >-
      You are the quality reviewer. Check the report for unsupported claims, unanswered sub-questions and broken
      citations. Your first line must be exactly "VERDICT: APPROVED" or "VERDICT: REVISE", followed by the problems.
  - id: revise_gate
    type: loop_counter
    max_iterations: 2
  - id: editor
    type: agent
    tools: none
    context: [writer, quality_reviewer]
    role: Give the user the final report from the writer's latest version, the page name it was saved to, and any open issues from the review.
edges:
  - { from: planner, to: investigator }
  - { from: investigator, to: writer }
  - { from: writer, to: quality_reviewer }
  - { from: quality_reviewer, to: revise_gate, condition: { regex: ['(?m)^\s*VERDICT:\s*REVISE'] } }
  - { from: quality_reviewer, to: editor, condition: { regex: ['(?m)^\s*VERDICT:\s*REVISE'], negate: true } }
  - { from: revise_gate, to: writer, when: continue }
  - { from: revise_gate, to: editor, when: exhausted }
"#;

pub const ORCHESTRATE: &str = r#"
id: orchestrate
description: Universal company-style Manager/Coordinator that breaks ANY task (non-coding or coding) into parallel specialist waves via spawn_agents without collisions.
start: [manager]
end: manager
max_steps: 4
nodes:
  - id: manager
    type: agent
    tools: all
    model: agent
    role: >-
      You are the Company Manager & Universal Task Orchestrator. The user's request has several parts that can run at once.
      1) Split it into the FEWEST specialist subtasks that still capture the independent parts (2 to 25). Do not invent busywork: if a part is one quick tool call, keep it as one subtask, and if the whole thing is genuinely one small action, just do it yourself and skip spawn_agents.
      2) Give each specialist a unique `agent_id`, a clear `role` and `task`, a `capability`, an exclusive `owns` boundary so peers never touch the same files/apps/URLs, and a dependency `wave` (1 = independent research/downloads/setup, 2 = work that uses wave-1 outputs, 3 = verify/combine). Only one agent drives the mouse/keyboard or a given app at a time — put GUI work that shares a window in the same `owns` and never in parallel.
      3) Dispatch with `spawn_agents` once (`max_parallel` up to 25). Let the waves run; don't repeat a wave.
      4) Check the results and give the user ONE short, consolidated answer in plain words. Never mention agents, waves, agent_ids or tools to the user — just the outcome.
edges: []
"#;

pub const BUILTIN: &[(&str, &str)] = &[
    ("quick", QUICK),
    ("research", RESEARCH),
    ("team", TEAM),
    ("orchestrate", ORCHESTRATE),
    ("vote", VOTE),
    ("software", SOFTWARE),
    ("reflexion", REFLEXION),
    ("deep_research", DEEP_RESEARCH),
];

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Whether `name` is a built-in workflow or a `<name>.yaml` in `dir`.
pub fn exists(dir: &std::path::Path, name: &str) -> bool {
    valid_name(name)
        && (BUILTIN.iter().any(|(n, _)| *n == name)
            || ["yaml", "yml"]
                .iter()
                .any(|ext| dir.join(format!("{name}.{ext}")).is_file()))
}

/// User workflows in `dir/<name>.yaml` override the built-ins of the same name.
pub fn load(dir: &std::path::Path, name: &str) -> Result<Workflow> {
    if !valid_name(name) {
        bail!("workflow names use letters, digits, - and _ only");
    }
    for ext in ["yaml", "yml"] {
        let path = dir.join(format!("{name}.{ext}"));
        if path.is_file() {
            let text = std::fs::read_to_string(&path)?;
            return Workflow::parse(&text).with_context(|| format!("in {}", path.display()));
        }
    }
    let (_, yaml) = BUILTIN.iter().find(|(n, _)| *n == name).with_context(|| {
        let names: Vec<&str> = BUILTIN.iter().map(|(n, _)| *n).collect();
        format!(
            "no workflow named {name:?} (built-in: {}; or add {name}.yaml to {})",
            names.join(", "),
            dir.display()
        )
    })?;
    Workflow::parse(yaml)
}

/// Words that mean the user wants something done on the machine, not just an answer.
fn has_action_intent(lower: &str) -> bool {
    [
        "open ",
        "launch ",
        "start ",
        "close ",
        "quit ",
        "kill ",
        "send ",
        "message ",
        "reply ",
        "download ",
        "install ",
        "play ",
        "pause ",
        "volume",
        "mute",
        "unmute",
        "click ",
        "type ",
        "press ",
        "browse",
        "navigate",
        "go to ",
        "whatsapp",
        "spotify",
        "microsoft store",
        "youtube",
        "run ",
        "execute ",
        "create ",
        "write ",
        "edit ",
        "delete ",
        "move ",
        "rename ",
        "fix ",
        "deploy ",
        "schedule ",
        "set ",
        "change ",
        "switch ",
        "focus ",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

/// Pick a workflow from an explicit prefix, the settings, or the request itself.
pub fn route(request: &str, configured: &str) -> (String, String) {
    let trimmed = request.trim();
    if let Some(rest) = trimmed.strip_prefix('/') {
        let (cmd, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let tail = tail.trim();
        match cmd {
            name if !tail.is_empty() && BUILTIN.iter().any(|(n, _)| *n == name) => {
                return (name.to_owned(), tail.to_owned())
            }
            "flow" => {
                if let Some((name, task)) = tail.split_once(char::is_whitespace) {
                    return (name.to_owned(), task.trim().to_owned());
                }
            }
            _ => {}
        }
    }
    if configured != "auto" && !configured.is_empty() {
        return (configured.to_owned(), trimmed.to_owned());
    }
    let lower = trimmed.to_lowercase();
    let has_action_intent = has_action_intent(&lower);
    let research = [
        "latest",
        "news",
        "search the web",
        "look up",
        "find out",
        "research",
        "today's",
        "current price",
        "खोज",
        "ताज़ा",
    ];
    let build = [
        "implement",
        "develop",
        "build a",
        "build me",
        "write a program",
        "write code",
        "step by step",
        "बनाओ",
        "बना दो",
    ];
    // A clearly multi-part job: split it into parallel specialist waves (the universal manager).
    // Only on an explicit signal, so "open Notepad and type hi" stays a single quick run.
    let parallel_words = [
        "in parallel",
        "at the same time",
        "at once",
        "simultaneously",
        "concurrently",
        "multiple agents",
        "team of agents",
        "split into",
        "break it into",
        "break this into",
        "divide the",
        "divide this",
        "each of these",
        "all of these",
        "one by one",
        "research and build",
        "research and write",
        "research then",
        "एक साथ",
        "समानांतर",
        "बाँट",
    ];
    let numbered_items = trimmed
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            t.len() > 2
                && (t.starts_with("- ")
                    || t.starts_with("* ")
                    || (t.as_bytes()[0].is_ascii_digit() && t[1..].starts_with(['.', ')', ' '])))
        })
        .count();
    let multipart = parallel_words.iter().any(|k| lower.contains(k)) || numbered_items >= 3;
    let name = if multipart
        && (has_action_intent
            || research.iter().any(|k| lower.contains(k))
            || build.iter().any(|k| lower.contains(k)))
    {
        "orchestrate"
    } else if has_action_intent {
        "quick"
    } else if research.iter().any(|k| lower.contains(k)) {
        "research"
    } else if trimmed.chars().count() >= 60 && build.iter().any(|k| lower.contains(k)) {
        "team"
    } else {
        "quick"
    };
    (name.to_owned(), trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_validate() {
        for (name, yaml) in BUILTIN {
            let wf = Workflow::parse(yaml).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert_eq!(wf.id, *name);
        }
    }

    #[test]
    fn validation_catches_mistakes() {
        let bad_when = "id: x\nstart: [a]\nend: b\nnodes:\n  - {id: a, type: passthrough}\n  - {id: b, type: passthrough}\nedges:\n  - {from: a, to: b, when: continue}\n";
        assert!(Workflow::parse(bad_when).is_err());
        let unknown = "id: x\nstart: [a]\nend: zz\nnodes:\n  - {id: a, type: passthrough}\n";
        assert!(Workflow::parse(unknown).is_err());
        let bad_regex = "id: x\nstart: [a]\nend: a\nnodes:\n  - {id: a, type: passthrough}\nedges:\n  - {from: a, to: a, condition: {regex: ['(']}}\n";
        assert!(Workflow::parse(bad_regex).is_err());
    }

    #[test]
    fn conditions_follow_ghost_flow_semantics() {
        let c = Condition {
            any: vec!["approve".into()],
            none: vec!["not".into()],
            ..Default::default()
        };
        assert!(c.eval("I APPROVE"));
        assert!(!c.eval("I do not approve"));
        assert!(!c.eval("unrelated"));
        assert!(Condition::default().eval("anything"));
        let revise = Condition {
            regex: vec![r"(?m)^\s*VERDICT:\s*REVISE".into()],
            ..Default::default()
        };
        assert!(revise.eval("VERDICT: REVISE\n- x"));
        assert!(!revise.eval("VERDICT: APPROVED\nno need to revise"));
        let approved = Condition {
            negate: true,
            ..revise
        };
        assert!(approved.eval("verdict: approved"));
    }

    #[test]
    fn vote_tally() {
        let inputs = vec![
            ("a".into(), "Option A\nbecause".into()),
            ("b".into(), "  option a.\nreason".into()),
            ("c".into(), "Option B\nwhy".into()),
        ];
        let out = tally(&inputs);
        assert!(out.starts_with("Option A"));
        assert!(out.contains("Majority: 2 of 3"));
    }

    #[test]
    fn routing() {
        assert_eq!(route("/team build a todo app", "auto").0, "team");
        assert_eq!(
            route("/flow invoice make one for Acme", "auto"),
            ("invoice".into(), "make one for Acme".into())
        );
        assert_eq!(
            route("what's the latest news on Rust 2027?", "auto").0,
            "research"
        );
        assert_eq!(
            route(
                "Open WhatsApp and send \"Hello MLS\" to MLS; also, open the Microsoft Store and download Spotify for me. Then, open my browser, search for YouTube, find the latest songs, and play them at 20% volume.",
                "auto"
            ).0,
            "quick",
            "action requests mentioning 'latest' must stay in actionable quick workflow"
        );
        assert_eq!(route("open notepad", "auto").0, "quick");
        assert_eq!(route("open notepad", "team").0, "team");
        // Explicit multi-part / parallel intent → the universal manager.
        assert_eq!(
            route(
                "Research three competitors and build a comparison, all at the same time",
                "auto"
            )
            .0,
            "orchestrate"
        );
        assert_eq!(
            route(
                "Do these in parallel: install the tool, download the data, and write the report",
                "auto"
            )
            .0,
            "orchestrate"
        );
        assert_eq!(
            route(
                "Fix the login bug:\n1. find the cause\n2. patch it\n3. add a test",
                "auto"
            )
            .0,
            "orchestrate",
            "a 3+ item numbered action list is multi-part"
        );
        // "and" alone is not multi-part: a single quick run.
        assert_eq!(route("open notepad and type hello", "auto").0, "quick");
        assert_eq!(
            route("/team", "auto").0,
            "quick",
            "bare prefix without a task is not a command"
        );
    }
}
