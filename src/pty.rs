//! Asynchronous pseudo-terminal (PTY) management using `portable-pty` for Ghost.
//!
//! Establishes real-time pseudo-terminal sessions on Windows using ConPTY.
//! Manages input and output streams asynchronously, enabling real-time command
//! execution and shared terminal visibility between user and agent.

use anyhow::{bail, Context, Result};
use once_cell::sync::Lazy;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize, SlavePty};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

const MAX_OUTPUT_BYTES: usize = 512 * 1024; // 512 KB output ring buffer

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PtyInfo {
    pub id: String,
    pub owner: String,
    pub shell: String,
    pub cols: u16,
    pub rows: u16,
    pub is_alive: bool,
    pub buffered_bytes: usize,
}

struct ActiveSession {
    id: String,
    owner: String,
    shell: String,
    cols: u16,
    rows: u16,
    master: Mutex<Box<dyn MasterPty + Send>>,
    _slave: Mutex<Box<dyn SlavePty + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    output_buffer: Arc<RwLock<Vec<u8>>>,
    alive: Arc<AtomicBool>,
}

static SESSIONS: Lazy<Arc<RwLock<HashMap<String, ActiveSession>>>> =
    Lazy::new(|| Arc::new(RwLock::new(HashMap::new())));

static SESSION_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Spawn a new pseudo-terminal session (ConPTY on Windows).
pub fn spawn(owner: Option<&str>, shell: Option<&str>, cols: u16, rows: u16) -> Result<String> {
    let pty_system = native_pty_system();
    let size = PtySize {
        rows: if rows == 0 { 24 } else { rows },
        cols: if cols == 0 { 80 } else { cols },
        pixel_width: 0,
        pixel_height: 0,
    };

    let pair = pty_system
        .openpty(size)
        .context("Failed to open native pseudo-terminal")?;

    let default_shell = if cfg!(windows) {
        "powershell.exe"
    } else {
        "/bin/sh"
    };
    let target_shell = shell.unwrap_or(default_shell);

    let tokens: Vec<&str> = target_shell.split_whitespace().collect();
    let bin = tokens.first().copied().unwrap_or(default_shell);
    let mut cmd = CommandBuilder::new(bin);
    if tokens.len() > 1 {
        cmd.args(&tokens[1..]);
    } else if cfg!(windows) && bin.to_lowercase().contains("powershell") {
        cmd.args(["-NoLogo"]);
    }

    let child = pair
        .slave
        .spawn_command(cmd)
        .context("Failed to spawn process in pseudo-terminal")?;

    let reader = pair
        .master
        .try_clone_reader()
        .context("Failed to clone PTY master reader")?;
    let raw_writer = pair
        .master
        .take_writer()
        .context("Failed to take PTY master writer")?;
    let writer = Arc::new(Mutex::new(raw_writer));

    let session_num = SESSION_COUNTER.fetch_add(1, Ordering::SeqCst);
    let session_id = format!("pty-{session_num}");

    let output_buffer = Arc::new(RwLock::new(Vec::new()));
    let alive = Arc::new(AtomicBool::new(true));

    // Spawn dedicated asynchronous output streaming thread
    let reader_buf = output_buffer.clone();
    let reader_alive = alive.clone();
    let thread_id = session_id.clone();
    let reply_writer = writer.clone();

    std::thread::Builder::new()
        .name(format!("ghost-pty-{}", session_id))
        .spawn(move || {
            let mut r = reader;
            let mut chunk = [0u8; 4096];
            loop {
                match r.read(&mut chunk) {
                    Ok(0) => {
                        // EOF
                        reader_alive.store(false, Ordering::SeqCst);
                        tracing::info!("PTY session {thread_id} stream reached EOF");
                        break;
                    }
                    Ok(n) => {
                        let received = &chunk[..n];
                        // Auto-respond to terminal Device Status Report (DSR \x1b[6n) cursor queries
                        if received.windows(4).any(|w| w == b"\x1b[6n") {
                            if let Ok(mut w) = reply_writer.lock() {
                                let _ = w.write_all(b"\x1b[1;1R");
                                let _ = w.flush();
                            }
                        }

                        let mut buf = reader_buf.write().unwrap();
                        buf.extend_from_slice(received);
                        if buf.len() > MAX_OUTPUT_BYTES {
                            let excess = buf.len() - MAX_OUTPUT_BYTES;
                            buf.drain(0..excess);
                        }
                    }
                    Err(e) => {
                        reader_alive.store(false, Ordering::SeqCst);
                        tracing::debug!("PTY session {thread_id} read ended: {e}");
                        break;
                    }
                }
            }
        })
        .expect("pty reader thread spawn");

    let session = ActiveSession {
        id: session_id.clone(),
        owner: owner.unwrap_or_default().to_string(),
        shell: target_shell.to_string(),
        cols: size.cols,
        rows: size.rows,
        master: Mutex::new(pair.master),
        _slave: Mutex::new(pair.slave),
        child: Mutex::new(child),
        writer,
        output_buffer,
        alive,
    };

    for old in to_retire() {
        let _ = close(&old);
    }
    SESSIONS
        .write()
        .unwrap()
        .insert(session_id.clone(), session);
    tracing::info!("Created PTY session {session_id} running {target_shell}");
    Ok(session_id)
}

/// Write data or keystrokes into a PTY session asynchronously.
pub fn write(session_id: &str, data: &str) -> Result<()> {
    let sessions = SESSIONS.read().unwrap();
    let session = sessions
        .get(session_id)
        .with_context(|| format!("PTY session {session_id} not found"))?;

    if !session.alive.load(Ordering::SeqCst) {
        bail!("PTY session {session_id} process has exited");
    }

    let mut writer = session.writer.lock().unwrap();
    writer
        .write_all(data.as_bytes())
        .context("Failed to write to PTY master stream")?;
    writer.flush().ok();
    Ok(())
}

/// Read output from a PTY session. If `clear` is true, drains the read bytes from the buffer.
pub fn read(session_id: &str, clear: bool) -> Result<String> {
    let sessions = SESSIONS.read().unwrap();
    let session = sessions
        .get(session_id)
        .with_context(|| format!("PTY session {session_id} not found"))?;

    let mut buf = session.output_buffer.write().unwrap();
    let text = String::from_utf8_lossy(&buf).to_string();
    if clear {
        buf.clear();
    }
    Ok(text)
}

/// Resize a PTY session's dimensions.
pub fn resize(session_id: &str, cols: u16, rows: u16) -> Result<()> {
    let mut sessions = SESSIONS.write().unwrap();
    let session = sessions
        .get_mut(session_id)
        .with_context(|| format!("PTY session {session_id} not found"))?;

    let size = PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    };
    session
        .master
        .lock()
        .unwrap()
        .resize(size)
        .context("Failed to resize PTY master")?;
    session.cols = cols;
    session.rows = rows;
    Ok(())
}

/// Close and terminate a PTY session.
pub fn close(session_id: &str) -> Result<()> {
    let mut sessions = SESSIONS.write().unwrap();
    if let Some(session) = sessions.remove(session_id) {
        session.alive.store(false, Ordering::SeqCst);
        if let Ok(mut ch) = session.child.lock() {
            let _ = ch.kill();
        }
        drop(session.master);
        Ok(())
    } else {
        bail!("PTY session {session_id} not found");
    }
}

/// At most this many terminals stay open; agents often forget to close theirs.
const MAX_SESSIONS: usize = 8;

/// Which terminals to close before a new one opens, so there is room for it:
/// finished ones first, then the oldest.
fn to_retire() -> Vec<String> {
    let sessions = SESSIONS.read().unwrap();
    let mut all: Vec<(bool, u64, String)> = sessions
        .values()
        .map(|s| {
            let n = s.id.trim_start_matches("pty-").parse().unwrap_or(0);
            (s.alive.load(Ordering::SeqCst), n, s.id.clone())
        })
        .collect();
    retire_order(&mut all, MAX_SESSIONS)
}

fn retire_order(all: &mut [(bool, u64, String)], max: usize) -> Vec<String> {
    let extra = (all.len() + 1).saturating_sub(max);
    all.sort(); // dead (false) before alive, then oldest first
    all.iter()
        .take(extra)
        .map(|(_, _, id)| id.clone())
        .collect()
}

/// Close and terminate all active PTY sessions (used on clean shutdown).
pub fn close_all() {
    let ids: Vec<String> = SESSIONS.read().unwrap().keys().cloned().collect();
    for id in ids {
        let _ = close(&id);
    }
}

/// List all currently active PTY sessions.
pub fn list_sessions() -> Vec<PtyInfo> {
    let sessions = SESSIONS.read().unwrap();
    sessions
        .values()
        .map(|s| PtyInfo {
            id: s.id.clone(),
            owner: s.owner.clone(),
            shell: s.shell.clone(),
            cols: s.cols,
            rows: s.rows,
            is_alive: s.alive.load(Ordering::SeqCst),
            buffered_bytes: s.output_buffer.read().unwrap().len(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_and_oldest_terminals_make_room() {
        let mut few = vec![(true, 1, "pty-1".to_owned())];
        assert!(retire_order(&mut few, 8).is_empty());
        let mut full: Vec<(bool, u64, String)> =
            (1..=8).map(|n| (n != 5, n, format!("pty-{n}"))).collect();
        assert_eq!(
            retire_order(&mut full, 8),
            vec!["pty-5".to_owned()],
            "the finished one goes first"
        );
        let mut busy: Vec<(bool, u64, String)> =
            (1..=8).map(|n| (true, n, format!("pty-{n}"))).collect();
        assert_eq!(
            retire_order(&mut busy, 8),
            vec!["pty-1".to_owned()],
            "then the oldest"
        );
    }

    #[test]
    fn test_pty_lifecycle_spawn_write_read_close() {
        let shell = if cfg!(windows) {
            "cmd.exe /c echo GHOST_PTY_OK"
        } else {
            "sh -c 'echo GHOST_PTY_OK'"
        };
        let session_id = spawn(None, Some(shell), 80, 24).expect("spawn PTY session");
        assert!(session_id.starts_with("pty-"));

        // Verify active in session list
        let active = list_sessions();
        assert!(active.iter().any(|s| s.id == session_id));

        // Read output with polling timeout
        let start = std::time::Instant::now();
        let mut found = false;
        let mut last_out = String::new();
        while start.elapsed() < std::time::Duration::from_secs(5) {
            let out = read(&session_id, false).unwrap_or_default();
            last_out = out.clone();
            if out.contains("GHOST_PTY_OK") {
                found = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(found, "PTY output was: {:?}", last_out);

        // Resize session
        resize(&session_id, 100, 30).expect("resize PTY");

        // Close session
        close(&session_id).expect("close PTY");
        let active_after = list_sessions();
        assert!(!active_after.iter().any(|s| s.id == session_id));
    }
}
