//! Structured choice panels (GhostFuse JEV DNA).
//!
//! The model can ask the user to pick from a short list instead of guessing:
//! a clarification (up to 12 options) or a sourced comparison (up to 3 options,
//! each with at least one http(s) source).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::text::validate_http_url;

pub const TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PanelKind {
    Clarification,
    Comparison,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChoiceOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub details: Vec<String>,
    #[serde(default)]
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Panel {
    #[serde(default)]
    pub id: String,
    pub kind: PanelKind,
    pub title: String,
    pub options: Vec<ChoiceOption>,
    /// Asked by a background task, not the chat in front of the user. Set by
    /// Ghost, never by the model; the window uses it to tell the two apart.
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub background: bool,
    /// The exchange or job that asks, set by Ghost too: stopping it ends the question.
    #[serde(default, skip_deserializing, skip_serializing_if = "String::is_empty")]
    pub from: String,
}

fn short(field: &str, s: &str, max: usize) -> Result<()> {
    let n = s.trim().chars().count();
    if n == 0 || n > max {
        bail!("{field} must be 1-{max} characters");
    }
    Ok(())
}

impl Panel {
    pub fn validate(&self) -> Result<()> {
        short("title", &self.title, 200)?;
        if self.options.is_empty() || self.options.len() > 12 {
            bail!("a panel needs 1-12 options");
        }
        if self.kind == PanelKind::Comparison && self.options.len() > 3 {
            bail!("a comparison panel can show at most three options");
        }
        let mut ids = HashSet::new();
        for (i, o) in self.options.iter().enumerate() {
            short(&format!("options[{i}].id"), &o.id, 200)?;
            short(&format!("options[{i}].label"), &o.label, 200)?;
            if !ids.insert(o.id.as_str()) {
                bail!("duplicate option id {:?}", o.id);
            }
            if o.details.len() > 4 {
                bail!("options[{i}] has more than 4 details");
            }
            for d in &o.details {
                short(&format!("options[{i}].details"), d, 600)?;
            }
            if o.sources.len() > 5 {
                bail!("options[{i}] has more than 5 sources");
            }
            if self.kind == PanelKind::Comparison && o.sources.is_empty() {
                bail!("comparison options need sources (options[{i}])");
            }
            for s in &o.sources {
                short("source title", &s.title, 200)?;
                validate_http_url(&s.url)?;
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Choices {
    pending: Mutex<HashMap<String, (Panel, oneshot::Sender<String>)>>,
}

impl Choices {
    pub fn open(&self, mut panel: Panel) -> Result<(Panel, oneshot::Receiver<String>)> {
        panel.validate()?;
        panel.id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap()
            .insert(panel.id.clone(), (panel.clone(), tx));
        Ok((panel, rx))
    }

    pub async fn wait(
        &self,
        panel_id: &str,
        rx: oneshot::Receiver<String>,
        cancel: &CancellationToken,
    ) -> Option<String> {
        // Also when the waiting run is dropped in the middle of it.
        let _closed = scopeguard::guard((), |_| self.dismiss(panel_id));
        tokio::select! {
            r = rx => r.ok(),
            _ = tokio::time::sleep(TIMEOUT) => None,
            _ = cancel.cancelled() => None,
        }
    }

    /// Close a choice nobody can answer: the waiting run gets no answer at once
    /// instead of waiting for the timeout.
    pub fn dismiss(&self, panel_id: &str) {
        self.pending.lock().unwrap().remove(panel_id);
    }

    pub fn choose(&self, panel_id: &str, option_id: &str) -> Result<()> {
        let mut pending = self.pending.lock().unwrap();
        let Some((panel, _)) = pending.get(panel_id) else {
            bail!("This choice is no longer open.");
        };
        if !panel.options.iter().any(|o| o.id == option_id) {
            bail!("Selected option is missing from the panel.");
        }
        let (_, tx) = pending.remove(panel_id).expect("checked above");
        let _ = tx.send(option_id.to_owned());
        Ok(())
    }
}

// ── Free-text questions (GhostFlow `human` node and `call_user` tool) ──────────

#[derive(Debug, Clone, Serialize)]
pub struct Ask {
    pub id: String,
    pub question: String,
    /// The exchange or job that asks: stopping it ends the question.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
}

#[derive(Default)]
pub struct Asks {
    pending: Mutex<HashMap<String, oneshot::Sender<String>>>,
}

impl Asks {
    pub fn open(&self, question: &str) -> Result<(Ask, oneshot::Receiver<String>)> {
        short("question", question, 1000)?;
        let ask = Ask {
            id: uuid::Uuid::new_v4().to_string(),
            question: question.trim().to_owned(),
            from: String::new(),
        };
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(ask.id.clone(), tx);
        Ok((ask, rx))
    }

    pub async fn wait(
        &self,
        id: &str,
        rx: oneshot::Receiver<String>,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let _closed = scopeguard::guard((), |_| self.dismiss(id));
        tokio::select! {
            r = rx => r.ok(),
            _ = tokio::time::sleep(TIMEOUT) => None,
            _ = cancel.cancelled() => None,
        }
    }

    /// Close a question nobody can answer: the waiting run gets no answer at once.
    pub fn dismiss(&self, id: &str) {
        self.pending.lock().unwrap().remove(id);
    }

    pub fn answer(&self, id: &str, text: &str) -> Result<()> {
        short("answer", text, 8000)?;
        let tx = self
            .pending
            .lock()
            .unwrap()
            .remove(id)
            .ok_or_else(|| anyhow::anyhow!("This question is no longer open."))?;
        let _ = tx.send(text.trim().to_owned());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn ask_answer_flow() {
        let a = Asks::default();
        assert!(a.open("   ").is_err());
        let (ask, rx) = a.open("Which folder?").unwrap();
        assert!(a.answer(&ask.id, "").is_err());
        a.answer(&ask.id, " E:\\notes ").unwrap();
        assert_eq!(
            a.wait(&ask.id, rx, &CancellationToken::new())
                .await
                .as_deref(),
            Some("E:\\notes")
        );
        assert!(a.answer(&ask.id, "again").is_err());
    }

    #[tokio::test]
    async fn dismissed_question_and_choice_end_at_once() {
        let never = CancellationToken::new();
        let a = Asks::default();
        let (ask, rx) = a.open("Which folder?").unwrap();
        a.dismiss(&ask.id);
        let waited = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            a.wait(&ask.id, rx, &never),
        );
        assert_eq!(waited.await.expect("no ten-minute wait"), None);
        let c = Choices::default();
        let (p, rx) = c
            .open(panel(
                json!({"kind":"clarification","title":"t","options":[{"id":"x","label":"X"}]}),
            ))
            .unwrap();
        c.dismiss(&p.id);
        let waited =
            tokio::time::timeout(std::time::Duration::from_secs(2), c.wait(&p.id, rx, &never));
        assert_eq!(waited.await.expect("no ten-minute wait"), None);
        assert!(c.choose(&p.id, "x").is_err());
    }

    #[tokio::test]
    async fn a_dropped_wait_closes_its_question() {
        let never = CancellationToken::new();
        let a = Asks::default();
        let (ask, rx) = a.open("Which folder?").unwrap();
        let stopped = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            a.wait(&ask.id, rx, &never),
        );
        assert!(stopped.await.is_err());
        assert!(
            a.answer(&ask.id, "too late").is_err(),
            "nobody waits for it any more"
        );
    }

    fn panel(v: serde_json::Value) -> Panel {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn validation_rules() {
        let ok = panel(
            json!({"kind":"clarification","title":"Which file?","options":[{"id":"a","label":"A"},{"id":"b","label":"B"}]}),
        );
        assert!(ok.validate().is_ok());
        let dup = panel(
            json!({"kind":"clarification","title":"t","options":[{"id":"a","label":"A"},{"id":"a","label":"B"}]}),
        );
        assert!(dup.validate().is_err());
        let unsourced =
            panel(json!({"kind":"comparison","title":"t","options":[{"id":"a","label":"A"}]}));
        assert!(unsourced.validate().is_err());
        let four = panel(json!({"kind":"comparison","title":"t","options":[
            {"id":"a","label":"A","sources":[{"title":"s","url":"https://a.example"}]},
            {"id":"b","label":"B","sources":[{"title":"s","url":"https://b.example"}]},
            {"id":"c","label":"C","sources":[{"title":"s","url":"https://c.example"}]},
            {"id":"d","label":"D","sources":[{"title":"s","url":"https://d.example"}]}]}));
        assert!(four.validate().is_err());
        let bad_url = panel(json!({"kind":"comparison","title":"t","options":[
            {"id":"a","label":"A","sources":[{"title":"s","url":"javascript:alert(1)"}]}]}));
        assert!(bad_url.validate().is_err());
    }

    #[test]
    fn background_mark_is_ghosts_not_the_models() {
        let mut p = panel(
            json!({"kind":"clarification","title":"t","background":true,"from":"j1","options":[{"id":"x","label":"X"}]}),
        );
        assert!(
            !p.background && p.from.is_empty(),
            "the model cannot mark its own panel"
        );
        let shown = serde_json::to_value(&p).unwrap();
        assert!(shown.get("background").is_none() && shown.get("from").is_none());
        p.background = true;
        p.from = "j2".into();
        let shown = serde_json::to_value(&p).unwrap();
        assert_eq!(
            (&shown["background"], &shown["from"]),
            (&json!(true), &json!("j2"))
        );
    }

    #[tokio::test]
    async fn choose_flow() {
        let c = Choices::default();
        let (p, rx) = c
            .open(panel(
                json!({"kind":"clarification","title":"t","options":[{"id":"x","label":"X"}]}),
            ))
            .unwrap();
        assert!(c.choose(&p.id, "nope").is_err());
        c.choose(&p.id, "x").unwrap();
        assert_eq!(
            c.wait(&p.id, rx, &CancellationToken::new())
                .await
                .as_deref(),
            Some("x")
        );
    }
}
