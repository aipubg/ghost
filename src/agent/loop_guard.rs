//! LoopGuard — prevents infinite tool-call cycles, ping-pong loops, and
//! redundant large outputs (synthesizing OpenJarvis, hermes-agent, and ruflo).
//!
//! Features:
//! - Canonical JSON SHA-256 signatures (order-independent key hashing)
//! - Exact-call repeat counting (warn before block)
//! - Ping-pong cycle detection (A-B-A-B and A-B-C-A-B-C)
//! - Consecutive failure streaks (reset on progress/mutating success)
//! - Byte-identical large output deduplication within a turn

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::Instant;

const LARGE_DEDUP_MIN_CHARS: usize = 800;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopVerdict {
    Allow,
    Warn(String),
    Block(String),
}

pub struct LoopGuard {
    call_counts: HashMap<String, usize>,
    /// The last calls that ran: what was called, and what it returned.
    recent: Vec<(String, String)>,
    /// Per call: what it returned last, how often in a row it returned exactly that, the
    /// `epoch` it did so in, and when.
    repeats: HashMap<String, (String, usize, u64, Instant)>,
    /// Goes up whenever something was changed. Looking again after that is not repeating.
    epoch: u64,
    failure_streaks: HashMap<String, usize>,
    /// (tool, args_hash) -> (output_sha256, output_len_chars)
    last_outputs: HashMap<String, (String, usize)>,
    threshold: usize,
    pub tainted_by_injection: bool,
}
fn sha256_short(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    hex[..16].to_owned()
}

/// Deterministic canonical JSON representation (object keys sorted recursively).
pub fn canonical_json(v: &Value) -> String {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap_or_default(),
                        canonical_json(&map[k])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(","))
        }
        other => other.to_string(),
    }
}

/// Pressing a key, scrolling or clicking again is how work gets done: the same call with
/// the same reply is still progress.
fn moves_things(name: &str) -> bool {
    matches!(
        name,
        "browser_navigate"
            | "browser_action"
            | "browser_new_tab"
            | "browser_activate_tab"
            | "browser_close_tab"
            | "browser_eval"
            | "desktop"
            | "app_launch"
            | "app_close"
            | "focus_window"
            | "window_control"
            | "place_window"
            | "open"
            | "pty_terminal"
            | "write_file"
            | "edit_lines"
            | "replace_text"
            | "make_folder"
            | "move_path"
            | "copy_path"
            | "recycle_path"
    ) || name.starts_with("ghost_driver_element_")
}

/// A command only moves things along when it returned something new.
fn may_move_things(name: &str) -> bool {
    matches!(name, "run_shell" | "run_python" | "cli_anything") || name.starts_with("mcp_")
}

/// Any one call with the same arguments, however useful it looks.
const MOST_IDENTICAL: usize = 15;
/// After this long the world may have changed by itself, so looking again is allowed.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);

impl LoopGuard {
    pub fn new(threshold: usize) -> Self {
        Self {
            call_counts: HashMap::new(),
            recent: Vec::new(),
            repeats: HashMap::new(),
            epoch: 0,
            failure_streaks: HashMap::new(),
            last_outputs: HashMap::new(),
            threshold,
            tainted_by_injection: false,
        }
    }

    /// Legacy simple check: record a call and return `true` when the limit is exceeded.
    #[cfg(test)]
    pub fn record_and_check(&mut self, name: &str, input_preview: &str) -> bool {
        let head: String = input_preview.chars().take(120).collect();
        let count = self
            .call_counts
            .entry(format!("{name}:{head}"))
            .or_insert(0);
        *count += 1;
        *count > self.threshold
    }

    /// Whether this call may run. It goes by what the same call returned before: taking a
    /// page snapshot after every click is normal, getting the same snapshot three times
    /// with nothing done in between is a loop.
    pub fn check_call(&mut self, name: &str, input: &Value) -> LoopVerdict {
        let sig = format!("{name}:{}", sha256_short(&canonical_json(input)));

        let fail_streak = self.failure_streaks.get(name).copied().unwrap_or(0);
        if fail_streak >= 6 {
            // Held back once, then one more try: the next one may be written differently.
            self.failure_streaks.insert(name.to_owned(), 4);
            return LoopVerdict::Block(format!(
                "[Loop blocked: '{name}' failed {fail_streak} times in a row. Nothing ran. Read the last error, then use another tool or clearly different arguments.]"
            ));
        }

        let mut warn = None;
        if let Some((_, times, epoch, at)) = self.repeats.get(&sig) {
            if *epoch == self.epoch && at.elapsed() < LOOK_AGAIN {
                if *times >= self.threshold {
                    return LoopVerdict::Block(format!(
                        "[Loop detected: '{name}' returned exactly the same result {times} times and nothing was changed in between. Nothing ran. Use that result, do something that changes the situation, or finish.]"
                    ));
                }
                if *times + 1 == self.threshold && self.threshold >= 2 {
                    warn = Some(LoopVerdict::Warn(format!(
                        "[Notice: '{name}' with these arguments has already returned the same result {times} times; avoid repeating it without changing anything.]"
                    )));
                }
            }
        }
        let total = self.call_counts.entry(sig.clone()).or_insert(0);
        *total += 1;
        if *total > MOST_IDENTICAL && moves_things(name) {
            return LoopVerdict::Block(format!(
                "[Loop detected: '{name}' was called {total} times with identical arguments. Nothing ran. Try a different approach or conclude.]"
            ));
        }

        // A-B-A-B-A-B or A-B-C three times over, with the same replies every time.
        for period in [2usize, 3usize] {
            let need = period * 3;
            if self.recent.len() >= need {
                let tail = &self.recent[self.recent.len() - need..];
                let pat = &tail[..period];
                if pat.iter().collect::<std::collections::HashSet<_>>().len() > 1
                    && tail.chunks(period).all(|c| c == pat)
                    && pat[0].0 == sig
                {
                    self.recent.clear();
                    return LoopVerdict::Block(format!(
                        "[Ping-pong loop detected: the same {period} calls went round three times with the same results. Nothing ran. Change approach.]"
                    ));
                }
            }
        }
        warn.unwrap_or(LoopVerdict::Allow)
    }

    /// Record tool execution outcome; updates failure streaks, invalidates cached
    /// output hashes on mutations, and returns a compact dedup stub if a large
    /// identical read result was already returned in this turn.
    pub fn record_outcome(
        &mut self,
        name: &str,
        input: &Value,
        ok: bool,
        output_text: &str,
    ) -> Option<String> {
        if output_text.starts_with("[Ghost shield:") {
            self.tainted_by_injection = true;
        }
        let sig = format!("{name}:{}", sha256_short(&canonical_json(input)));
        let out_hash = sha256_short(output_text);
        self.recent.push((sig.clone(), out_hash.clone()));
        if self.recent.len() > 24 {
            let excess = self.recent.len() - 24;
            self.recent.drain(..excess);
        }
        let epoch = self.epoch;
        let last = self
            .repeats
            .entry(sig.clone())
            .or_insert_with(|| (String::new(), 0, epoch, Instant::now()));
        let new_result = last.0 != out_hash;
        if new_result || last.2 != epoch {
            *last = (out_hash.clone(), 1, epoch, Instant::now());
        } else {
            last.1 += 1;
            last.3 = Instant::now();
        }

        if !ok {
            *self.failure_streaks.entry(name.to_owned()).or_insert(0) += 1;
            return None;
        }
        self.failure_streaks.remove(name);
        if moves_things(name) || (may_move_things(name) && new_result) {
            self.epoch += 1;
        }
        if moves_things(name) {
            self.failure_streaks.clear();
            self.last_outputs.clear();
            return None;
        }

        let len = output_text.chars().count();
        if len < LARGE_DEDUP_MIN_CHARS {
            return None;
        }
        if let Some((prev_hash, prev_len)) = self.last_outputs.get(&sig) {
            if *prev_hash == out_hash && *prev_len == len {
                return Some(format!(
                    "[Identical result to earlier '{name}' call ({len} chars, unchanged). Reuse the earlier output instead of re-reading.]"
                ));
            }
        }
        self.last_outputs.insert(sig, (out_hash, len));
        None
    }

    #[cfg(test)]
    pub fn reset(&mut self) {
        self.call_counts.clear();
        self.recent.clear();
        self.repeats.clear();
        self.failure_streaks.clear();
        self.last_outputs.clear();
        self.tainted_by_injection = false;
    }
}
impl Default for LoopGuard {
    fn default() -> Self {
        Self::new(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn blocks_after_threshold() {
        let mut g = LoopGuard::new(2);
        assert!(!g.record_and_check("shell", "ls"));
        assert!(!g.record_and_check("shell", "ls"));
        assert!(
            g.record_and_check("shell", "ls"),
            "third call should trigger"
        );
        // Different tool is fine
        assert!(!g.record_and_check("read_file", "foo.txt"));
    }

    #[test]
    fn canonical_json_and_ping_pong_and_dedup() {
        let mut g = LoopGuard::new(4);
        // Order-independent JSON equivalence
        assert_eq!(
            canonical_json(&json!({"b": 2, "a": 1})),
            canonical_json(&json!({"a": 1, "b": 2}))
        );
        // Going round between the same two calls with the same replies is blocked.
        for i in 0..6 {
            let tool = if i % 2 == 0 { "read_file" } else { "list_dir" };
            assert!(
                !matches!(
                    g.check_call(tool, &json!({"path": "E:\\"})),
                    LoopVerdict::Block(_)
                ),
                "step {i}"
            );
            g.record_outcome(tool, &json!({"path": "E:\\"}), true, tool);
        }
        assert!(matches!(
            g.check_call("read_file", &json!({"path": "E:\\"})),
            LoopVerdict::Block(_)
        ));
        g.reset();
        let big = "x".repeat(900);
        assert!(g
            .record_outcome("read_file", &json!({"path": "a"}), true, &big)
            .is_none());
        let stub = g.record_outcome("read_file", &json!({"path": "a"}), true, &big);
        assert!(
            stub.is_some(),
            "repeat identical large read should be stubbed"
        );
        // Mutating tool clears cached read hashes
        assert!(g
            .record_outcome(
                "write_file",
                &json!({"path": "a", "content": "y"}),
                true,
                "ok"
            )
            .is_none());
        assert!(g
            .record_outcome("read_file", &json!({"path": "a"}), true, &big)
            .is_none());
    }

    #[test]
    fn working_is_not_looping() {
        let mut g = LoopGuard::default();
        let none = json!({});
        // click, look, click, look … ten times: the page is never "seen too often".
        for i in 0..10 {
            let click = json!({"kind": "click", "ref": format!("e{i}")});
            assert_eq!(g.check_call("browser_action", &click), LoopVerdict::Allow);
            g.record_outcome("browser_action", &click, true, "clicked");
            assert_eq!(
                g.check_call("browser_snapshot", &none),
                LoopVerdict::Allow,
                "look {i}"
            );
            g.record_outcome("browser_snapshot", &none, true, &format!("page {}", i / 2));
        }
        // Scrolling down eight times with the same words back.
        let scroll = json!({"kind": "scroll"});
        for _ in 0..8 {
            assert_eq!(g.check_call("browser_action", &scroll), LoopVerdict::Allow);
            g.record_outcome("browser_action", &scroll, true, "scrolled");
        }
        // The same look, over and over, with nothing done.
        for i in 0..3 {
            assert!(
                !matches!(g.check_call("see_screen", &none), LoopVerdict::Block(_)),
                "{i}"
            );
            g.record_outcome("see_screen", &none, true, "a desktop");
        }
        assert!(matches!(
            g.check_call("see_screen", &none),
            LoopVerdict::Block(_)
        ));
        g.record_outcome(
            "desktop",
            &json!({"action": "act", "steps": [{"do": "key", "keys": "enter"}]}),
            true,
            "pressed",
        );
        assert_eq!(
            g.check_call("see_screen", &none),
            LoopVerdict::Allow,
            "something was done, so looking again is fine"
        );
    }

    #[test]
    fn repeating_a_failing_call_is_stopped_and_one_tool_is_never_lost_for_good() {
        let mut g = LoopGuard::default();
        let same = json!({"command": "x && y"});
        for _ in 0..3 {
            g.check_call("run_shell", &same);
            g.record_outcome("run_shell", &same, false, "error");
        }
        assert!(
            matches!(g.check_call("run_shell", &same), LoopVerdict::Block(_)),
            "the same failing call"
        );
        for i in 0..3 {
            let other = json!({"command": format!("try {i}")});
            assert_eq!(g.check_call("run_shell", &other), LoopVerdict::Allow);
            g.record_outcome("run_shell", &other, false, &format!("error {i}"));
        }
        assert!(
            matches!(
                g.check_call("run_shell", &json!({"command": "try 9"})),
                LoopVerdict::Block(_)
            ),
            "six failures in a row"
        );
        assert_eq!(
            g.check_call("run_shell", &json!({"command": "try 9"})),
            LoopVerdict::Allow,
            "then it may be tried again"
        );
    }
    #[test]
    fn reset_clears_counts() {
        let mut g = LoopGuard::new(1);
        g.record_and_check("shell", "ls");
        assert!(g.record_and_check("shell", "ls"));
        g.reset();
        assert!(!g.record_and_check("shell", "ls"));
    }
}
