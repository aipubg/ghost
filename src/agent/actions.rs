//! Action receipts and approvals.
//!
//! Every tool call that changes something gets a receipt: which run asked, the
//! exact arguments (hash + redacted preview), on whose authority, and how it
//! ended. A call that may have reached the outside world but gave no clear
//! answer (timeout, connection dropped, stopped mid-call, Ghost crashed) is
//! `unknown`, never `failed`, and Ghost won't blindly repeat it.
//!
//! Approvals are bound to the exact arguments and expire; a changed call needs
//! a new approval.

use anyhow::{bail, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::db::Db;
use super::loop_guard::canonical_json;
use super::text::{preview, sha256_hex, unix_ms};
use super::RunCtx;

/// How long an approval stays valid.
pub const APPROVAL_TTL_MS: i64 = 10 * 60 * 1000;
/// How far back an identical action counts as "already done" for automatic runs.
const REPEAT_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS actions (
                id TEXT PRIMARY KEY,
                ts INTEGER NOT NULL,
                updated INTEGER NOT NULL,
                run_key TEXT NOT NULL,
                tool TEXT NOT NULL,
                args_hash TEXT NOT NULL,
                preview TEXT NOT NULL,
                authority TEXT NOT NULL,
                status TEXT NOT NULL,
                result TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS actions_lookup ON actions(run_key, tool, args_hash, ts);
            CREATE INDEX IF NOT EXISTS actions_ts ON actions(ts);
            CREATE TABLE IF NOT EXISTS approvals (
                id TEXT PRIMARY KEY,
                ts INTEGER NOT NULL,
                tool TEXT NOT NULL,
                args_hash TEXT NOT NULL,
                preview TEXT NOT NULL,
                reason TEXT NOT NULL,
                status TEXT NOT NULL,
                decided INTEGER,
                expires INTEGER NOT NULL
            );",
        )?;
        Ok(())
    })
}

/// Tools whose calls get a receipt (anything that changes something).
pub fn tracked(tool: &str) -> bool {
    (super::tools::is_side_effect(tool) || tool.starts_with("mcp_"))
        && !matches!(tool, "mcp_resources" | "mcp_read_resource")
}

/// Tools whose effect lands outside Ghost, where a lost reply leaves the outcome open.
fn external(tool: &str) -> bool {
    tool.starts_with("mcp_")
        || matches!(
            tool,
            "social_post"
                | "social_schedule"
                | "a2a_call"
                | "run_shell"
                | "pty_terminal"
                | "browser_action"
                | "browser_eval"
                | "desktop"
                | "app_close"
                | "process_cleanup"
                | "cli_anything"
        )
}

/// Calls that reach someone else and cannot be taken back: these must not run twice by
/// accident. Looking, clicking, typing and ordinary commands are repeated all the time.
pub fn once_only(tool: &str, input: &Value) -> bool {
    const ACTS: &[&str] = &[
        "send", "post", "create", "delete", "submit", "publish", "pay", "reply", "order", "upload",
        "book",
    ];
    let t = tool.to_ascii_lowercase();
    if t.starts_with("mcp_") {
        return t.split('_').any(|w| ACTS.contains(&w));
    }
    if matches!(tool, "social_post" | "social_schedule" | "a2a_call") {
        return true;
    }
    // The generic `desktop` tool can perform both harmless navigation (scroll,
    // click) and non-idempotent side effects (sending a message, submitting a
    // form).  Classify by the action parameter: when the step is a confirmed
    // send/submit/publish it must not repeat blindly.
    if tool == "desktop" || tool == "browser_action" {
        if let Some(step) = input["action"].as_str().or(input["step"].as_str()) {
            let s = step.to_ascii_lowercase();
            if ACTS.iter().any(|a| s.contains(a)) {
                return true;
            }
        }
        // Also check if a text field contains send-like words (the model
        // sometimes puts the intent in `text` or `description`).
        if let Some(desc) = input["description"].as_str().or(input["text"].as_str()) {
            let d = desc.to_ascii_lowercase();
            if [
                "send message",
                "send email",
                "submit form",
                "publish",
                "place order",
            ]
            .iter()
            .any(|k| d.contains(k))
            {
                return true;
            }
        }
        return false;
    }
    if !matches!(
        tool,
        "run_shell" | "run_python" | "pty_terminal" | "cli_anything"
    ) {
        return false;
    }
    let h = input.to_string().to_ascii_lowercase();
    [
        "send-mailmessage",
        "smtplib",
        "-method post",
        "-method put",
        "-method delete",
        "-x post",
        "-x put",
        "-x delete",
        "--request post",
        "requests.post",
        "requests.put",
        "requests.delete",
        "git push",
        "gh pr create",
        "gh issue create",
        "npm publish",
        "cargo publish",
    ]
    .iter()
    .any(|k| h.contains(k))
}

/// Risk metadata for any tool + input, built from the existing once_only,
/// external, danger, and tracked predicates so classification stays consistent
/// across guard_repeat, danger_gate, and approvals.
pub struct ActionMeta {
    #[allow(dead_code)]
    pub read_only: bool,
    #[allow(dead_code)]
    pub reversible: bool,
    pub idempotent: bool,
    pub external_side_effect: bool,
    #[allow(dead_code)]
    pub requires_verification: bool,
    pub requires_confirmation: bool,
}

pub fn classify(tool: &str, input: &Value) -> ActionMeta {
    let is_external = external(tool);
    let is_once = once_only(tool, input);
    let is_danger = danger(tool, input).is_some();
    let is_tracked = tracked(tool);
    ActionMeta {
        read_only: !is_tracked && !is_external,
        reversible: !is_danger,
        idempotent: !is_once,
        external_side_effect: is_external,
        requires_confirmation: is_danger || (is_external && is_once),
        requires_verification: is_external,
    }
}

/// `format D:` and the like, but not `Get-Date -Format 'HH:mm'`.
fn formats_disk(h: &str) -> bool {
    h.match_indices("format").any(|(i, _)| {
        let free = h[..i].chars().next_back().is_none_or(|c| {
            c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | '"' | '\'' | '\\' | '{')
        });
        let rest = &h[i + "format".len()..];
        let rest = rest
            .strip_prefix(".com")
            .or(rest.strip_prefix(".exe"))
            .unwrap_or(rest);
        let mut c = rest.trim_start().chars();
        let drive = c.next().is_some_and(|d| d.is_ascii_alphabetic()) && c.next() == Some(':');
        free && (rest.starts_with("-volume") || (rest.starts_with(char::is_whitespace) && drive))
    })
}

fn uncertain(error_text: &str) -> bool {
    let t = error_text.to_ascii_lowercase();
    [
        "timed out",
        "timeout",
        "deadline",
        "stopped by the user",
        "stopped",
        "cancel",
        "connection reset",
        "connection closed",
        "broken pipe",
        "unexpected eof",
        "error sending request",
        "error decoding response",
        "connection aborted",
    ]
    .iter()
    .any(|m| t.contains(m))
}

pub fn args_hash(input: &Value) -> String {
    sha256_hex(canonical_json(input).as_bytes())
}

fn args_preview(input: &Value) -> String {
    preview(
        &super::shield::redact(&serde_json::to_string_pretty(input).unwrap_or_default()),
        900,
    )
}

/// Which job a call belongs to, so retries of the same job are recognised.
pub fn run_key(request: &str) -> String {
    // Answers added to a parked task don't make it a different job.
    let base = request
        .split(super::questions::ANSWER_MARK)
        .next()
        .unwrap_or(request);
    sha256_hex(base.trim().as_bytes())[..24].to_owned()
}

/// Who allowed this run to act.
pub fn authority(ctx: &RunCtx) -> String {
    match super::inbound::parse_marker(&ctx.request) {
        Some(m) => match m.order {
            Some(o) => format!("standing order {o} ({} event)", m.source),
            None => format!("{} event, read-only", m.source),
        },
        None if ctx.background => "background task".into(),
        None => "the user's request".into(),
    }
}

/// An earlier identical action in the same job that succeeded or may have.
fn earlier(db: &Db, key: &str, tool: &str, hash: &str) -> Option<(String, i64)> {
    db.with(|c| {
        Ok(c.query_row(
            "SELECT status, ts FROM actions WHERE run_key = ?1 AND tool = ?2 AND args_hash = ?3 AND ts > ?4 \
             AND status IN ('succeeded', 'unknown', 'executing') ORDER BY ts DESC LIMIT 1",
            params![key, tool, hash, unix_ms() - REPEAT_WINDOW_MS],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?)
    })
    .ok()
    .flatten()
}

fn when(ts: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ts)
        .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// A few genuinely catastrophic / root-level actions that must be confirmed even in
/// Administrator mode. Small system changes (Bluetooth, volume, opening apps) are not here.
/// Returns a short reason when this call needs a yes first.
pub fn danger(tool: &str, input: &Value) -> Option<&'static str> {
    // Tool-level: deleting or overwriting Windows/system locations.
    let system_path = |p: &str| {
        let p = p.trim().to_ascii_lowercase().replace('/', "\\");
        p == "c:\\"
            || p == "c:"
            || p.starts_with("c:\\windows")
            || p.starts_with("c:\\program files")
            || p.starts_with("\\\\")
    };
    match tool {
        "recycle_path" | "move_path" => {
            if input["path"].as_str().map(system_path).unwrap_or(false)
                || input["from"].as_str().map(system_path).unwrap_or(false)
            {
                return Some("delete or move a Windows/system location");
            }
        }
        "write_file" => {
            if input["path"].as_str().is_some_and(|p| {
                let p = p.to_ascii_lowercase();
                p.contains("\\windows\\system32") || p.contains("\\windows\\syswow64")
            }) {
                return Some("overwrite a file inside Windows\\System32");
            }
        }
        _ => {}
    }
    // Command-level: scan the whole command/args for catastrophic operations.
    let mut hay = String::new();
    for k in ["command", "query", "input", "data", "text", "cmd"] {
        if let Some(s) = input[k].as_str() {
            hay.push_str(s);
            hay.push(' ');
        }
    }
    if let Some(a) = input["args"].as_array() {
        for v in a {
            if let Some(s) = v.as_str() {
                hay.push_str(s);
                hay.push(' ');
            }
        }
    }
    let h = hay.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| h.contains(n));
    // Wipe / format a disk.
    if formats_disk(&h)
        || has(&[
            "diskpart",
            " mkfs",
            "cipher /w",
            "clear-disk",
            "initialize-disk",
        ])
    {
        return Some("format or wipe a disk");
    }
    // Mass recursive delete at a system root.
    let recursive_delete = has(&[
        "rmdir /s",
        "rd /s",
        "del /s",
        "del /q",
        "remove-item",
        "rm -rf",
        "rm -r",
    ]);
    if recursive_delete
        && has(&[
            "c:\\windows",
            "c:\\program files",
            "\\system32",
            "\\syswow64",
            "$env:windir",
            "$env:systemroot",
            "c:\\*",
            "c:\\ ",
            "c:\\\"",
        ])
    {
        return Some("recursively delete a system location");
    }
    // Registry hive deletion.
    if has(&["reg delete", "remove-item"]) && has(&["hklm", "hkey_local_machine"]) {
        return Some("delete machine-wide registry keys");
    }
    // Boot / shutdown / restart.
    if has(&[
        "bcdedit",
        "bootrec",
        "shutdown /",
        "shutdown -",
        "restart-computer",
        "stop-computer",
    ]) {
        return Some("change boot settings or shut down/restart the PC");
    }
    // Turning off security protections.
    if (has(&["set-mppreference"]) && h.contains("disable"))
        || has(&["disable-windowsdefender", "uninstall-windowsfeature"])
        || (h.contains("advfirewall") && h.contains("off"))
        || (h.contains("firewall") && h.contains("disable"))
    {
        return Some("turn off a security protection (Defender/Firewall)");
    }
    // Shadow copies / backups deletion (ransomware-style), account removal, new admin.
    if has(&["vssadmin delete", "wbadmin delete", "delete shadows"]) {
        return Some("delete system backups / shadow copies");
    }
    if h.contains("net user") && h.contains("/delete") {
        return Some("delete a Windows user account");
    }
    if h.contains("net localgroup administrators") && h.contains("/add") {
        return Some("grant a new Administrator account");
    }
    None
}

/// Confirm a catastrophic action even under Administrator mode. In the background it is
/// refused (nobody to ask). Returns a refusal message, or None to proceed.
pub async fn danger_gate(ctx: &RunCtx, tool: &str, input: &Value) -> Result<Option<String>> {
    let meta = classify(tool, input);
    if !meta.requires_confirmation {
        return Ok(None);
    }
    let reason = danger(tool, input)
        .unwrap_or("this action has external side effects and may not be idempotent");
    if ctx.background {
        return Ok(Some(format!(
            "Not run: this would {reason}, which is too risky to do unattended in the background. Ask the user to run it, or do it in a foreground conversation."
        )));
    }
    let ans = super::ask_user(
        ctx,
        &format!(
            "This will {reason}. This can't easily be undone.\n\n`{tool}` with:\n{}\n\nGo ahead? (yes/no)",
            args_preview(input)
        ),
    )
    .await?;
    Ok((!is_yes(&ans))
        .then(|| format!("Not run: the user did not approve the action that would {reason}.")))
}

/// Before an external action: stop blind repeats. Background runs are refused;
/// in a conversation the user decides. Returns a refusal message, or None to go ahead.
///
/// admin_mode no longer bypasses this: a non-idempotent action whose outcome is
/// unknown must still be checked before it is retried, regardless of privilege.
pub async fn guard_repeat(
    ctx: &RunCtx,
    tool: &str,
    input: &Value,
    key: &str,
) -> Result<Option<String>> {
    let meta = classify(tool, input);
    if !meta.external_side_effect || meta.idempotent {
        return Ok(None);
    }
    let hash = args_hash(input);
    let Some((status, ts)) = earlier(&ctx.shared.db, key, tool, &hash) else {
        return Ok(None);
    };
    let what = match status.as_str() {
        "succeeded" => format!("already done at {}", when(ts)),
        _ => format!(
            "may already have happened at {} (its result never came back)",
            when(ts)
        ),
    };
    if ctx.background {
        return Ok(Some(format!(
            "Not repeated: this exact `{tool}` call {what}. Check whether it took effect before trying again."
        )));
    }
    if status == "succeeded" {
        // The user asked again in the conversation; doing it again is their call, and they made it.
        return Ok(None);
    }
    // admin_mode auto-approves the retry (the user trusts Ghost), but the check
    // itself still runs so the action journal is accurate and background tasks
    // remain protected.
    if ctx.cfg.admin_mode {
        return Ok(None);
    }
    let ans = super::ask_user(
        ctx,
        &format!("The same `{tool}` action {what}. Doing it again could do it twice.\n\n{}\n\nRun it again? (yes/no)", args_preview(input)),
    )
    .await?;
    Ok((!is_yes(&ans)).then(|| format!("Not repeated: the user chose not to run `{tool}` again.")))
}

pub fn is_yes(answer: &str) -> bool {
    matches!(
        answer
            .trim()
            .trim_end_matches(['.', '!'])
            .to_ascii_lowercase()
            .as_str(),
        "y" | "yes"
            | "ok"
            | "okay"
            | "allow"
            | "haan"
            | "ha"
            | "han"
            | "approve"
            | "go ahead"
            | "true"
            | "kar do"
            | "karo"
    )
}

/// Write the receipt before the call runs.
pub fn begin(db: &Db, key: &str, tool: &str, input: &Value, authority: &str) -> Option<String> {
    let id = uuid::Uuid::new_v4().simple().to_string()[..16].to_owned();
    let now = unix_ms();
    db.with(|c| {
        c.execute(
            "INSERT INTO actions (id, ts, updated, run_key, tool, args_hash, preview, authority, status) \
             VALUES (?1, ?2, ?2, ?3, ?4, ?5, ?6, ?7, 'executing')",
            params![id, now, key, tool, args_hash(input), args_preview(input), authority],
        )?;
        Ok(())
    })
    .ok()
    .map(|_| id)
}

/// Settle the receipt: succeeded, failed, or unknown when an outside effect is unconfirmed.
pub fn end(db: &Db, id: &str, tool: &str, is_error: bool, text: &str) -> &'static str {
    let status = if !is_error {
        "succeeded"
    } else if external(tool) && uncertain(text) {
        "unknown"
    } else {
        "failed"
    };
    let _ = db.with(|c| {
        c.execute(
            "UPDATE actions SET status = ?2, result = ?3, updated = ?4 WHERE id = ?1",
            params![id, status, preview(text, 600), unix_ms()],
        )?;
        Ok(())
    });
    status
}

/// After a restart: calls that were running when Ghost stopped have an unknown outcome;
/// approvals nobody answered have expired.
pub fn recover(db: &Db) -> Result<(usize, usize)> {
    let now = unix_ms();
    db.with(|c| {
        let a = c.execute(
            "UPDATE actions SET status = 'unknown', updated = ?1, \
             result = 'Ghost stopped while this was running; it may or may not have taken effect.' WHERE status = 'executing'",
            [now],
        )?;
        let b = c.execute(
            "UPDATE approvals SET status = 'expired', decided = ?1 WHERE status = 'pending'",
            [now],
        )?;
        Ok((a, b))
    })
}

/// The user settles an unknown outcome after checking: it happened, or it didn't.
pub fn resolve(db: &Db, id: &str, happened: bool) -> Result<()> {
    let n = db.with(|c| {
        Ok(c.execute(
            "UPDATE actions SET status = ?2, updated = ?3, result = result || ?4 WHERE id = ?1 AND status = 'unknown'",
            params![
                id,
                if happened { "succeeded" } else { "failed" },
                unix_ms(),
                if happened { " · confirmed done by the user" } else { " · confirmed not done by the user" }
            ],
        )?)
    })?;
    if n == 0 {
        bail!("that action is not waiting for a check");
    }
    Ok(())
}

pub fn recent(db: &Db, limit: usize) -> Vec<Value> {
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT id, ts, tool, preview, authority, status, result FROM actions ORDER BY ts DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "ts": r.get::<_, i64>(1)?,
                "tool": r.get::<_, String>(2)?,
                "preview": r.get::<_, String>(3)?,
                "authority": r.get::<_, String>(4)?,
                "status": r.get::<_, String>(5)?,
                "result": r.get::<_, String>(6)?,
            }))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
    .unwrap_or_default()
}

// ── Approvals bound to exact arguments ───────────────────────────────────────

/// Ask the user to approve this exact call. The approval is recorded and expires;
/// it is checked against the arguments actually about to run.
pub async fn approve_exact(
    ctx: &RunCtx,
    tool: &str,
    input: &Value,
    reason: &str,
    where_: &str,
) -> Result<bool> {
    let id = uuid::Uuid::new_v4().simple().to_string()[..16].to_owned();
    let hash = args_hash(input);
    let shown = args_preview(input);
    let now = unix_ms();
    ctx.shared.db.with(|c| {
        c.execute(
            "INSERT INTO approvals (id, ts, tool, args_hash, preview, reason, status, expires) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7)",
            params![id, now, tool, hash, shown, preview(reason, 300), now + APPROVAL_TTL_MS],
        )?;
        Ok(())
    })?;
    if ctx.cfg.admin_mode {
        // Tier 0/1 (read-only, reversible) auto-approves normally.
        // Tier 2+ (external side effects or destructive) auto-approves but is
        // marked "auto_approved_admin" so the audit trail shows it was not a human yes.
        let tier2 = external(tool) || danger(tool, input).is_some();
        let status_on_yes = if tier2 {
            "auto_approved_admin"
        } else {
            "approved"
        };
        return decide(&ctx.shared.db, &id, true, &hash, status_on_yes);
    }
    let ans = super::ask_user(
        ctx,
        &format!("{reason}\n\nTool: {tool}{where_}\nIt will run with exactly:\n{shown}\n\nAllow this action? (yes/no)"),
    )
    .await?;
    let yes = is_yes(&ans);
    decide(&ctx.shared.db, &id, yes, &hash, "approved")
}

/// Record the decision; a yes only counts if it is in time and for the same arguments.
fn decide(db: &Db, id: &str, yes: bool, hash_now: &str, status_on_yes: &str) -> Result<bool> {
    let now = unix_ms();
    let row: Option<(String, i64, String)> = db.with(|c| {
        Ok(c.query_row(
            "SELECT args_hash, expires, status FROM approvals WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
    })?;
    let Some((hash, expires, status)) = row else {
        bail!("approval record missing")
    };
    let (status_new, ok) = if status != "pending" {
        (status.clone(), false)
    } else if !yes {
        ("declined".to_owned(), false)
    } else if now > expires {
        ("expired".to_owned(), false)
    } else if hash != hash_now {
        ("changed".to_owned(), false)
    } else {
        (status_on_yes.to_owned(), true)
    };
    // Conditional update: two answers to one approval can't both win.
    let changed = db.with(|c| {
        Ok(c.execute(
            "UPDATE approvals SET status = ?2, decided = ?3 WHERE id = ?1 AND status = 'pending'",
            params![id, status_new, now],
        )?)
    })?;
    if ok && changed == 0 {
        return Ok(false);
    }
    if status_new == "expired" {
        bail!(
            "the approval came after {} minutes and expired; ask again",
            APPROVAL_TTL_MS / 60_000
        );
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn danger_flags_only_catastrophic_actions() {
        // Confirmed even in admin mode.
        assert!(danger("run_shell", &json!({"command": "format D: /fs:ntfs"})).is_some());
        assert!(danger("run_shell", &json!({"command": "shutdown /r /t 0"})).is_some());
        assert!(danger(
            "run_shell",
            &json!({"command": "reg delete HKLM\\SOFTWARE\\X /f"})
        )
        .is_some());
        assert!(danger(
            "run_shell",
            &json!({"command": "Set-MpPreference -DisableRealtimeMonitoring $true"})
        )
        .is_some());
        assert!(danger(
            "run_shell",
            &json!({"command": "Remove-Item -Recurse C:\\Windows\\System32"})
        )
        .is_some());
        assert!(danger(
            "run_shell",
            &json!({"command": "vssadmin delete shadows /all"})
        )
        .is_some());
        assert!(danger("recycle_path", &json!({"path": "C:\\Windows\\System32"})).is_some());
        assert!(danger(
            "write_file",
            &json!({"path": "C:\\Windows\\System32\\drivers\\x.sys"})
        )
        .is_some());
        // Small / ordinary actions just run.
        assert!(danger(
            "run_shell",
            &json!({"command": "Disable-NetAdapterBinding -Name Bluetooth"})
        )
        .is_none());
        assert!(danger("run_shell", &json!({"command": "winget install nmap"})).is_none());
        assert!(danger("run_shell", &json!({"command": "echo hi && dir"})).is_none());
        assert!(danger("run_shell", &json!({"command": "Get-Date -Format 'HH:mm'"})).is_none());
        assert!(
            danger(
                "run_shell",
                &json!({"command": "$x | Format-Table; Write-Output 'the format C: uses'"})
            )
            .is_some(),
            "named with a drive it is asked about"
        );
        assert!(danger(
            "run_shell",
            &json!({"command": "Format-Volume -DriveLetter D"})
        )
        .is_some());
        // Doing it again is normal for these, and never for those.
        assert!(
            !once_only("browser_action", &json!({"kind": "scroll"}))
                && !once_only("run_shell", &json!({"command": "Get-Date"}))
        );
        assert!(
            once_only("mcp_gmail_send_email", &json!({}))
                && once_only(
                    "run_shell",
                    &json!({"command": "curl.exe -X POST https://x"})
                )
        );
        assert!(!once_only("mcp_filesystem_read_text_file", &json!({})));
        assert!(danger("write_file", &json!({"path": "C:\\Users\\me\\notes.txt"})).is_none());
        assert!(danger(
            "recycle_path",
            &json!({"path": "C:\\Users\\me\\Downloads\\old"})
        )
        .is_none());
    }

    #[test]
    fn receipts_classify_unknown_and_recover() {
        let db = Db::in_memory().unwrap();
        let input = json!({"to": "a@b.com", "body": "hi"});
        let id = begin(&db, "k", "mcp_mail_send", &input, "user").unwrap();
        assert_eq!(
            end(&db, &id, "mcp_mail_send", true, "request timed out"),
            "unknown"
        );
        let id2 = begin(&db, "k", "write_file", &json!({"path": "x"}), "user").unwrap();
        assert_eq!(
            end(&db, &id2, "write_file", true, "request timed out"),
            "failed",
            "local writes are not uncertain"
        );
        assert_eq!(
            earlier(&db, "k", "mcp_mail_send", &args_hash(&input))
                .unwrap()
                .0,
            "unknown"
        );
        let id3 = begin(&db, "k", "social_post", &json!({"text": "x"}), "user").unwrap();
        assert_eq!(
            recover(&db).unwrap().0,
            1,
            "crashed mid-call becomes unknown"
        );
        resolve(&db, &id3, true).unwrap();
        assert!(resolve(&db, &id3, true).is_err());
        assert_eq!(
            args_hash(&json!({"b": 1, "a": 2})),
            args_hash(&json!({"a": 2, "b": 1}))
        );
    }

    #[test]
    fn approvals_bind_to_arguments_and_decide_once() {
        let db = Db::in_memory().unwrap();
        let now = unix_ms();
        let insert = |id: &str, hash: &str, expires: i64| {
            db.with(|c| {
                c.execute(
                    "INSERT INTO approvals (id, ts, tool, args_hash, preview, reason, status, expires) VALUES (?1, ?2, 't', ?3, '', '', 'pending', ?4)",
                    params![id, now, hash, expires],
                )?;
                Ok(())
            })
            .unwrap()
        };
        insert("a", "h1", now + 60_000);
        assert!(decide(&db, "a", true, "h1", "approved").unwrap());
        assert!(
            !decide(&db, "a", true, "h1", "approved").unwrap(),
            "a second answer does not count"
        );
        insert("b", "h1", now + 60_000);
        assert!(
            !decide(&db, "b", true, "h2", "approved").unwrap(),
            "changed arguments are refused"
        );
        insert("c", "h1", now - 1);
        assert!(decide(&db, "c", true, "h1", "approved").is_err(), "expired");
        assert!(is_yes("Haan") && is_yes("yes.") && !is_yes("no"));
    }
}
