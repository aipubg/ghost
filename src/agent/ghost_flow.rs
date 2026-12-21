//! Client for the HTTP API of a Temporal server (temporal.io, docs at
//! https://docs.temporal.io), behind Ghost's `ghost_flow_*` tools.
//!
//! Temporal serves it at:
//!   http[s]://<host>:<http-port>/api/v1/namespaces/{namespace}/...
//!
//! Default local addresses (`temporal server start-dev`):
//!   gRPC:  localhost:7233  (server)
//!   HTTP:  localhost:8233  (web UI, which serves the same API)
//!
//! All requests and responses are JSON. Input/output payloads are
//! base64-encoded inside a Payloads envelope, as Temporal's API defines.

use anyhow::{bail, Context, Result};
use base64::Engine;
use reqwest::blocking::Client;
use serde_json::{json, Value};

// ── Client ────────────────────────────────────────────────────────────────────

pub struct FlowClient {
    client: Client,
    base_url: String,
    pub namespace: String,
    pub identity: String,
}

impl FlowClient {
    /// Create a new client targeting the ghost_flow HTTP API.
    /// `base_url` defaults to `http://localhost:8233`.
    pub fn new(base_url: Option<&str>, namespace: Option<&str>) -> Self {
        Self {
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
            base_url: base_url
                .unwrap_or("http://localhost:8233")
                .trim_end_matches('/')
                .to_owned(),
            namespace: namespace.unwrap_or("default").to_owned(),
            identity: "ghost-agent".to_owned(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!(
            "{}/api/v1/namespaces/{}{}",
            self.base_url, self.namespace, path
        )
    }

    /// A server that is not there says so once, in words, instead of a socket error.
    fn send(
        &self,
        request: reqwest::blocking::RequestBuilder,
        what: String,
    ) -> Result<reqwest::blocking::Response> {
        request.send().map_err(|e| {
            if e.is_connect() || e.is_timeout() {
                anyhow::anyhow!(
                    "No Temporal server answers at {}. The ghost_flow tools need one: start it (for example `temporal server start-dev`) or give its address as base_url.",
                    self.base_url
                )
            } else {
                anyhow::Error::new(e).context(what)
            }
        })
    }

    fn get(&self, path: &str) -> Result<Value> {
        let url = self.url(path);
        let resp = self.send(self.client.get(&url), format!("GET {url}"))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .with_context(|| format!("parse JSON from GET {url}"))?;
        if !status.is_success() {
            bail!("ghost_flow API error {status}: {}", error_msg(&body));
        }
        Ok(body)
    }

    fn post(&self, path: &str, payload: Value) -> Result<Value> {
        let url = self.url(path);
        let resp = self.send(self.client.post(&url).json(&payload), format!("POST {url}"))?;
        let status = resp.status();
        let body: Value = resp
            .json()
            .with_context(|| format!("parse JSON from POST {url}"))?;
        if !status.is_success() {
            bail!("ghost_flow API error {status}: {}", error_msg(&body));
        }
        Ok(body)
    }

    // ── Workflow lifecycle ────────────────────────────────────────────────────

    /// Start a new workflow execution.
    /// `input` is any JSON value — it will be base64-encoded per ghost_flow's payload spec.
    pub fn start_workflow(
        &self,
        workflow_id: &str,
        workflow_type: &str,
        task_queue: &str,
        input: Option<&Value>,
        execution_timeout_secs: Option<u64>,
    ) -> Result<StartWorkflowResponse> {
        let mut body = json!({
            "workflowId": workflow_id,
            "workflowType": { "name": workflow_type },
            "taskQueue": { "name": task_queue },
            "identity": self.identity,
        });
        if let Some(inp) = input {
            body["input"] = json!({ "payloads": [encode_payload(inp)] });
        }
        if let Some(secs) = execution_timeout_secs {
            body["workflowExecutionTimeout"] = json!(format!("{secs}s"));
        }
        let v = self.post("/workflows", body)?;
        Ok(StartWorkflowResponse {
            workflow_id: workflow_id.to_owned(),
            run_id: v["runId"].as_str().unwrap_or("").to_owned(),
        })
    }

    /// Send a signal to a running workflow.
    pub fn signal_workflow(
        &self,
        workflow_id: &str,
        signal_name: &str,
        input: Option<&Value>,
    ) -> Result<()> {
        let mut body = json!({ "identity": self.identity });
        if let Some(inp) = input {
            body["input"] = json!({ "payloads": [encode_payload(inp)] });
        }
        self.post(
            &format!("/workflows/{workflow_id}/signal/{signal_name}"),
            body,
        )?;
        Ok(())
    }

    /// Query a running workflow's state.
    pub fn query_workflow(
        &self,
        workflow_id: &str,
        query_type: &str,
        args: Option<&Value>,
    ) -> Result<Value> {
        let mut body = json!({ "query": { "queryType": query_type } });
        if let Some(a) = args {
            body["query"]["queryArgs"] = json!({ "payloads": [encode_payload(a)] });
        }
        let resp = self.post(
            &format!("/workflows/{workflow_id}/query/{query_type}"),
            body,
        )?;
        // Decode the query result payload
        if let Some(payloads) = resp["queryResult"]["payloads"].as_array() {
            if let Some(first) = payloads.first() {
                return Ok(decode_payload(first).unwrap_or_else(|_| first.clone()));
            }
        }
        Ok(resp)
    }

    /// Get detailed information about a workflow execution.
    pub fn describe_workflow(&self, workflow_id: &str) -> Result<Value> {
        self.get(&format!("/workflows/{workflow_id}"))
    }

    /// List workflow executions with an optional query filter (ghost_flow query syntax).
    pub fn list_workflows(
        &self,
        query: Option<&str>,
        max_count: Option<u32>,
    ) -> Result<Vec<Value>> {
        let mut path = "/workflows?".to_owned();
        if let Some(q) = query {
            path.push_str(&format!("query={}&", urlencoding::encode(q)));
        }
        if let Some(n) = max_count {
            path.push_str(&format!("pageSize={n}&"));
        }
        let resp = self.get(path.trim_end_matches('&').trim_end_matches('?'))?;
        Ok(resp["executions"].as_array().cloned().unwrap_or_default())
    }

    /// Terminate a workflow execution.
    pub fn terminate_workflow(&self, workflow_id: &str, reason: &str) -> Result<()> {
        self.post(
            &format!("/workflows/{workflow_id}/terminate"),
            json!({ "reason": reason, "identity": self.identity }),
        )?;
        Ok(())
    }

    /// Create or update a schedule (ghost_flow schedules allow cron-style workflow triggers).
    pub fn create_schedule(
        &self,
        schedule_id: &str,
        workflow_id: &str,
        workflow_type: &str,
        task_queue: &str,
        cron_expression: &str,
        input: Option<&Value>,
    ) -> Result<String> {
        let mut action = json!({
            "startWorkflow": {
                "workflowId": workflow_id,
                "workflowType": { "name": workflow_type },
                "taskQueue": { "name": task_queue },
            }
        });
        if let Some(inp) = input {
            action["startWorkflow"]["input"] = json!({ "payloads": [encode_payload(inp)] });
        }
        let body = json!({
            "schedule": {
                "spec": { "cronString": cron_expression },
                "action": action,
            },
            "identity": self.identity,
        });
        let v = self.post(&format!("/schedules/{schedule_id}"), body)?;
        Ok(v["conflictToken"].as_str().unwrap_or("ok").to_owned())
    }
}

// ── Response types ────────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct StartWorkflowResponse {
    pub workflow_id: String,
    pub run_id: String,
}

impl StartWorkflowResponse {
    pub fn summary(&self) -> String {
        format!(
            "Started workflow '{}' (run_id: {})",
            self.workflow_id, self.run_id
        )
    }
}

// ── Payload encoding (ghost_flow's base64+metadata envelope) ───────────────────

/// Encode a JSON value as a ghost_flow payload (data encoding: json/plain).
fn encode_payload(value: &Value) -> Value {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    json!({
        "metadata": {
            "encoding": base64::engine::general_purpose::STANDARD.encode(b"json/plain"),
        },
        "data": b64,
    })
}

/// Decode a ghost_flow payload back to a JSON Value.
fn decode_payload(payload: &Value) -> Result<Value> {
    let b64 = payload["data"].as_str().context("missing data field")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn error_msg(body: &Value) -> String {
    body["message"]
        .as_str()
        .or_else(|| body["error"].as_str())
        .unwrap_or("unknown error")
        .to_owned()
}

// ── Describe helpers ──────────────────────────────────────────────────────────

/// Format a workflow description result for display.
pub fn format_describe(resp: &Value) -> String {
    let exec = &resp["workflowExecutionInfo"];
    let wf_id = exec["execution"]["workflowId"].as_str().unwrap_or("?");
    let run_id = exec["execution"]["runId"].as_str().unwrap_or("?");
    let status = exec["status"].as_str().unwrap_or("?");
    let wf_type = exec["type"]["name"].as_str().unwrap_or("?");
    format!("workflow_id: {wf_id}\nrun_id: {run_id}\ntype: {wf_type}\nstatus: {status}")
}

/// Format a list of workflow executions for display.
pub fn format_list(executions: &[Value]) -> String {
    if executions.is_empty() {
        return "No workflows found.".to_owned();
    }
    executions
        .iter()
        .map(|e| {
            format!(
                "- {} ({}) [{}]",
                e["execution"]["workflowId"].as_str().unwrap_or("?"),
                e["type"]["name"].as_str().unwrap_or("?"),
                e["status"].as_str().unwrap_or("?"),
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
