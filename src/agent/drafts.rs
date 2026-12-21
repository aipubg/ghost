//! Email and calendar drafts: draft → preview → send, with version checks.
//!
//! The agent writes a draft (an email or a calendar event). Every edit makes a
//! new version, and an edit based on an old version is refused, so a change the
//! user made in between is never overwritten. Sending names the exact version
//! the user saw; if the draft changed after that, nothing is sent. The user
//! approves the exact text first, and a draft is sent once.
//!
//! Sending hands the finished item to the user's own app: an email opens as a
//! filled-in message in Outlook (or the default mail app), an event opens as an
//! .ics invitation in the calendar app. The final Send / Save click is theirs.

use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::db::Db;
use super::text::{preview, sha256_hex, unix_ms};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fields {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: String,
    pub body: String,
    /// Events: "2026-12-03 15:00" local time.
    pub start: String,
    pub end: String,
    pub location: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Draft {
    pub id: String,
    pub kind: String,
    pub version: i64,
    pub status: String,
    pub fields: Fields,
    pub updated: i64,
    pub sent_version: Option<i64>,
}

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS drafts (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                version INTEGER NOT NULL,
                status TEXT NOT NULL,
                fields TEXT NOT NULL,
                created INTEGER NOT NULL,
                updated INTEGER NOT NULL,
                sent_version INTEGER,
                sent_ts INTEGER
            );
            CREATE TABLE IF NOT EXISTS draft_versions (
                draft_id TEXT NOT NULL,
                version INTEGER NOT NULL,
                ts INTEGER NOT NULL,
                fields TEXT NOT NULL,
                PRIMARY KEY (draft_id, version)
            );",
        )?;
        let has_confirmed = {
            let mut st = c.prepare("PRAGMA table_info(drafts)")?;
            let cols = st.query_map([], |r| r.get::<_, String>(1))?;
            let found = cols.filter_map(|r| r.ok()).any(|n| n == "confirmed_ts");
            found
        };
        if !has_confirmed {
            c.execute_batch("ALTER TABLE drafts ADD COLUMN confirmed_ts INTEGER")?;
        }
        // Earlier versions called a draft sent as soon as it was opened in the mail app.
        c.execute(
            "UPDATE drafts SET status = 'opened' WHERE status = 'sent' AND confirmed_ts IS NULL",
            [],
        )?;
        Ok(())
    })
}

fn list_field(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.as_str())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
        Value::String(s) => s
            .split([',', ';'])
            .map(|x| x.trim().to_owned())
            .filter(|x| !x.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Apply the fields present in `input` (absent ones keep their value).
pub fn merge(mut f: Fields, input: &Value) -> Fields {
    if !input["to"].is_null() {
        f.to = list_field(&input["to"]);
    }
    if !input["cc"].is_null() {
        f.cc = list_field(&input["cc"]);
    }
    for (key, slot) in [
        ("subject", &mut f.subject),
        ("body", &mut f.body),
        ("start", &mut f.start),
        ("end", &mut f.end),
        ("location", &mut f.location),
    ] {
        if let Some(s) = input[key].as_str() {
            *slot = s.to_owned();
        }
    }
    f
}

fn validate(kind: &str, f: &Fields) -> Result<()> {
    let bad_addr = |a: &&String| !a.contains('@') || a.contains(char::is_whitespace);
    if let Some(a) = f.to.iter().chain(f.cc.iter()).find(bad_addr) {
        bail!("{a:?} is not an email address");
    }
    match kind {
        "email" => {
            if f.to.is_empty() {
                bail!("an email needs at least one recipient in `to`");
            }
        }
        "event" => {
            if f.subject.trim().is_empty() {
                bail!("an event needs a title in `subject`");
            }
            parse_local(&f.start).context("`start` must look like 2026-12-03 15:00")?;
            if !f.end.trim().is_empty() {
                let (s, e) = (parse_local(&f.start)?, parse_local(&f.end)?);
                if e <= s {
                    bail!("the event ends before it starts");
                }
            }
        }
        _ => bail!("kind must be email or event"),
    }
    Ok(())
}

fn parse_local(s: &str) -> Result<chrono::NaiveDateTime> {
    let s = s.trim().replace('T', " ");
    for fmt in ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(t) = chrono::NaiveDateTime::parse_from_str(&s, fmt) {
            return Ok(t);
        }
    }
    bail!("{s:?} is not a date and time like 2026-12-03 15:00")
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Draft> {
    let fields: String = r.get(4)?;
    Ok(Draft {
        id: r.get(0)?,
        kind: r.get(1)?,
        version: r.get(2)?,
        status: r.get(3)?,
        fields: serde_json::from_str(&fields).unwrap_or_default(),
        updated: r.get(5)?,
        sent_version: r.get(6)?,
    })
}

pub fn get(db: &Db, id: &str) -> Result<Draft> {
    db.with(|c| {
        Ok(c.query_row(
            "SELECT id, kind, version, status, fields, updated, sent_version FROM drafts WHERE id = ?1",
            [id.trim()],
            row,
        )
        .optional()?)
    })?
    .with_context(|| format!("no draft {id}"))
}

pub fn create(db: &Db, kind: &str, input: &Value) -> Result<Draft> {
    let kind = kind.trim().to_lowercase();
    let f = merge(Fields::default(), input);
    validate(&kind, &f)?;
    let id = uuid::Uuid::new_v4().simple().to_string()[..10].to_owned();
    let now = unix_ms();
    let text = serde_json::to_string(&f)?;
    db.with(|c| {
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO drafts (id, kind, version, status, fields, created, updated) VALUES (?1, ?2, 1, 'draft', ?3, ?4, ?4)",
            params![id, kind, text, now],
        )?;
        tx.execute("INSERT INTO draft_versions (draft_id, version, ts, fields) VALUES (?1, 1, ?2, ?3)", params![id, now, text])?;
        tx.commit()?;
        Ok(())
    })?;
    get(db, &id)
}

/// A new version; refused when `expected_version` is not the current one or it was already sent.
pub fn update(db: &Db, id: &str, expected_version: i64, input: &Value) -> Result<Draft> {
    let d = get(db, id)?;
    if d.status == "sent" {
        bail!(
            "this draft was already sent (version {}); make a new draft for a follow-up",
            d.sent_version.unwrap_or(d.version)
        );
    }
    if d.version != expected_version {
        bail!("conflict: the draft is now at version {}, not {expected_version}. Show it again and apply your change to the latest version.", d.version);
    }
    let f = merge(d.fields.clone(), input);
    validate(&d.kind, &f)?;
    let text = serde_json::to_string(&f)?;
    let now = unix_ms();
    let next = d.version + 1;
    let changed = db.with(|c| {
        let tx = c.transaction()?;
        // Conditional: two edits of the same version can't both land.
        let n = tx.execute(
            "UPDATE drafts SET version = ?3, fields = ?4, updated = ?5, status = 'draft' WHERE id = ?1 AND version = ?2 AND status IN ('draft', 'opened')",
            params![d.id, d.version, next, text, now],
        )?;
        if n > 0 {
            tx.execute("INSERT INTO draft_versions (draft_id, version, ts, fields) VALUES (?1, ?2, ?3, ?4)", params![d.id, next, now, text])?;
        }
        tx.commit()?;
        Ok(n)
    })?;
    if changed == 0 {
        bail!("conflict: the draft changed while this edit was being saved; show it again");
    }
    get(db, id)
}

/// What the user sees before approving: every field, exactly.
pub fn preview_text(d: &Draft) -> String {
    let f = &d.fields;
    let mut s = format!(
        "{} draft {} · version {}\n",
        if d.kind == "event" {
            "Calendar"
        } else {
            "Email"
        },
        d.id,
        d.version
    );
    if d.kind == "event" {
        s.push_str(&format!(
            "Title: {}\nWhen: {}{}\n",
            f.subject,
            f.start,
            if f.end.is_empty() {
                String::new()
            } else {
                format!(" – {}", f.end)
            }
        ));
        if !f.location.is_empty() {
            s.push_str(&format!("Where: {}\n", f.location));
        }
        if !f.to.is_empty() {
            s.push_str(&format!("Invitees: {}\n", f.to.join(", ")));
        }
    } else {
        s.push_str(&format!("To: {}\n", f.to.join(", ")));
        if !f.cc.is_empty() {
            s.push_str(&format!("Cc: {}\n", f.cc.join(", ")));
        }
        s.push_str(&format!("Subject: {}\n", f.subject));
    }
    s.push_str(&format!("\n{}\n", f.body));
    s
}

/// The fingerprint an approval is bound to.
pub fn content_hash(d: &Draft) -> String {
    sha256_hex(
        format!(
            "{}\0{}\0{}",
            d.id,
            d.version,
            serde_json::to_string(&d.fields).unwrap_or_default()
        )
        .as_bytes(),
    )
}

/// Check that `version` is still the one to send. Returns the draft.
pub fn ready_to_send(db: &Db, id: &str, version: i64) -> Result<Draft> {
    let d = get(db, id)?;
    if d.status == "sent" {
        bail!(
            "the user confirmed it was sent (version {}); it won't be sent twice",
            d.sent_version.unwrap_or(d.version)
        );
    }
    if d.version != version {
        bail!("not sent: the draft changed to version {} after version {version} was shown. Show the latest version to the user first.", d.version);
    }
    Ok(d)
}

/// Record that it was opened in the user's mail or calendar app. Whether they pressed
/// Send there is theirs to say, so it can still be changed or opened again.
pub fn mark_opened(db: &Db, d: &Draft) -> Result<bool> {
    db.with(|c| {
        Ok(c.execute(
            "UPDATE drafts SET status = 'opened', sent_version = ?2, sent_ts = ?3 WHERE id = ?1 AND version = ?2 AND status IN ('draft', 'opened')",
            params![d.id, d.version, unix_ms()],
        )? > 0)
    })
}

/// The user said it was sent. From here on it is finished.
pub fn confirm_sent(db: &Db, id: &str) -> Result<Draft> {
    let d = get(db, id)?;
    match d.status.as_str() {
        "sent" => return Ok(d),
        "opened" => {}
        _ => bail!("this draft has not been opened in the mail or calendar app yet"),
    }
    db.with(|c| {
        c.execute("UPDATE drafts SET status = 'sent', confirmed_ts = ?2 WHERE id = ?1 AND status = 'opened'", params![d.id, unix_ms()])?;
        Ok(())
    })?;
    get(db, id)
}

fn ics_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace('\n', "\\n")
}

/// An .ics invitation for an event draft (local times as floating times).
pub fn ics(d: &Draft) -> Result<String> {
    let f = &d.fields;
    let start = parse_local(&f.start)?;
    let end = if f.end.trim().is_empty() {
        start + chrono::Duration::hours(1)
    } else {
        parse_local(&f.end)?
    };
    let fmt = |t: chrono::NaiveDateTime| t.format("%Y%m%dT%H%M%S").to_string();
    let mut s = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Ghost//Drafts//EN\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\n");
    s.push_str(&format!("UID:{}-{}@ghost.local\r\n", d.id, d.version));
    s.push_str(&format!(
        "DTSTAMP:{}\r\n",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
    ));
    s.push_str(&format!("DTSTART:{}\r\nDTEND:{}\r\n", fmt(start), fmt(end)));
    s.push_str(&format!("SUMMARY:{}\r\n", ics_escape(&f.subject)));
    if !f.location.is_empty() {
        s.push_str(&format!("LOCATION:{}\r\n", ics_escape(&f.location)));
    }
    if !f.body.is_empty() {
        s.push_str(&format!("DESCRIPTION:{}\r\n", ics_escape(&f.body)));
    }
    for a in &f.to {
        s.push_str(&format!("ATTENDEE;RSVP=TRUE:mailto:{a}\r\n"));
    }
    s.push_str("END:VEVENT\r\nEND:VCALENDAR\r\n");
    Ok(s)
}

/// A mailto: link (most mail apps cap these around 2,000 characters).
pub fn mailto(d: &Draft) -> String {
    let f = &d.fields;
    let enc = |s: &str| urlencoding::encode(s).into_owned();
    let mut q = vec![
        format!("subject={}", enc(&f.subject)),
        format!("body={}", enc(&f.body)),
    ];
    if !f.cc.is_empty() {
        q.push(format!("cc={}", enc(&f.cc.join(","))));
    }
    format!(
        "mailto:{}?{}",
        f.to.iter().map(|a| enc(a)).collect::<Vec<_>>().join(","),
        q.join("&")
    )
}

/// Open the email in Outlook as an unsent message (falls back to the default mail app).
pub async fn open_email(d: &Draft) -> Result<String> {
    let f = d.fields.clone();
    let script = "$d = [Console]::In.ReadToEnd() | ConvertFrom-Json; \
        $o = New-Object -ComObject Outlook.Application; $m = $o.CreateItem(0); \
        $m.To = ($d.to -join '; '); $m.CC = ($d.cc -join '; '); $m.Subject = $d.subject; $m.Body = $d.body; $m.Display()";
    let outlook = async {
        use tokio::io::AsyncWriteExt;
        let mut cmd = tokio::process::Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        let mut child = cmd.spawn()?;
        let mut stdin = child.stdin.take().context("no stdin")?;
        stdin
            .write_all(serde_json::to_string(&f)?.as_bytes())
            .await?;
        drop(stdin);
        let out =
            tokio::time::timeout(std::time::Duration::from_secs(40), child.wait_with_output())
                .await??;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr));
        }
        Ok::<(), anyhow::Error>(())
    };
    match outlook.await {
        Ok(()) => Ok("Opened in Outlook as an unsent message — check it and press Send.".into()),
        Err(e) => {
            tracing::info!("Outlook not available ({e:#}); using the default mail app");
            let link = mailto(d);
            if link.len() > 2000 {
                bail!("Outlook isn't available and this email is too long for the default mail app's link; ask the user to copy it from the preview");
            }
            let l = link.clone();
            tokio::task::spawn_blocking(move || super::tools::shell_open(&l)).await??;
            Ok("Opened in the default mail app — check it and press Send.".into())
        }
    }
}

/// Write the event's .ics and open it in the calendar app.
pub async fn open_event(dir: &std::path::Path, d: &Draft) -> Result<String> {
    let folder = dir.join("drafts");
    std::fs::create_dir_all(&folder)?;
    let file = folder.join(format!("{}-v{}.ics", d.id, d.version));
    std::fs::write(&file, ics(d)?)?;
    let path = file.to_string_lossy().into_owned();
    tokio::task::spawn_blocking(move || super::tools::shell_open(&path)).await??;
    Ok(format!(
        "Opened the invitation in the calendar app ({}) — check it and save or send it there.",
        file.display()
    ))
}

pub fn recent(db: &Db, limit: usize) -> Vec<Value> {
    db.with(|c| {
        let mut st = c.prepare("SELECT id, kind, version, status, fields, updated, sent_version FROM drafts ORDER BY updated DESC LIMIT ?1")?;
        let rows = st.query_map([limit as i64], row)?;
        Ok(rows
            .filter_map(|r| r.ok())
            .map(|d| json!({ "id": d.id, "kind": d.kind, "version": d.version, "status": d.status,
                             "title": if d.fields.subject.is_empty() { d.fields.to.join(", ") } else { preview(&d.fields.subject, 80) },
                             "updated": d.updated }))
            .collect())
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_conflicts_and_single_send() {
        let db = Db::in_memory().unwrap();
        let d = create(
            &db,
            "email",
            &json!({"to": "a@b.com", "subject": "Hi", "body": "v1"}),
        )
        .unwrap();
        assert_eq!(d.version, 1);
        let d2 = update(&db, &d.id, 1, &json!({"body": "v2"})).unwrap();
        assert_eq!((d2.version, d2.fields.subject.as_str()), (2, "Hi"));
        assert!(
            update(&db, &d.id, 1, &json!({"body": "stale"})).is_err(),
            "an edit of an old version is refused"
        );
        assert!(
            ready_to_send(&db, &d.id, 1).is_err(),
            "sending a version that is no longer current is refused"
        );
        let ok = ready_to_send(&db, &d.id, 2).unwrap();
        assert_ne!(content_hash(&d), content_hash(&ok));
        assert!(confirm_sent(&db, &d.id).is_err(), "never opened");
        assert!(mark_opened(&db, &ok).unwrap());
        assert_eq!(
            get(&db, &d.id).unwrap().status,
            "opened",
            "opening it is not sending it"
        );
        assert!(
            ready_to_send(&db, &d.id, 2).is_ok(),
            "closed without sending: it can be opened again"
        );
        let d3 = update(&db, &d.id, 2, &json!({"body": "v3"})).unwrap();
        assert_eq!(
            (d3.version, d3.status.as_str()),
            (3, "draft"),
            "and still be changed"
        );
        assert!(
            !mark_opened(&db, &ok).unwrap(),
            "an old version is not opened"
        );
        assert!(mark_opened(&db, &d3).unwrap());
        assert_eq!(confirm_sent(&db, &d.id).unwrap().status, "sent");
        assert!(
            ready_to_send(&db, &d.id, 3).is_err()
                && update(&db, &d.id, 3, &json!({"body": "late"})).is_err(),
            "sent is final"
        );
        ensure_tables(&db).unwrap();
        assert_eq!(
            get(&db, &d.id).unwrap().status,
            "sent",
            "a confirmed one stays sent"
        );
        assert!(create(&db, "email", &json!({"to": "not an address"})).is_err());
        let e = create(&db, "event", &json!({"subject": "Review", "start": "2026-12-03 15:00", "end": "2026-12-03 16:00", "to": ["x@y.com"]})).unwrap();
        let cal = ics(&e).unwrap();
        assert!(
            cal.contains("DTSTART:20261203T150000")
                && cal.contains("ATTENDEE;RSVP=TRUE:mailto:x@y.com")
        );
        assert!(create(
            &db,
            "event",
            &json!({"subject": "Bad", "start": "2026-12-03 15:00", "end": "2026-12-03 14:00"})
        )
        .is_err());
        assert!(mailto(&ok).starts_with("mailto:a%40b.com?subject=Hi"));
    }
}
