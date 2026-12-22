//! Human takeover of the mouse and keyboard.
//!
//! While the user holds the controls, every Ghost action that would move the
//! pointer or type waits instead of fighting them. Ghost can also hand control
//! over itself (a sign-in, a CAPTCHA, a choice only the user can make) with
//! `hand_to_user`. When control comes back, the first desktop action does not
//! run blind: Ghost gets a fresh screenshot and a note that the screen may have
//! changed, and plans again from what is really there.

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Notify;

use super::provider::Image;
use super::text::unix_ms;
use super::RunCtx;

/// Longest an agent waits for the user to hand control back.
const MAX_WAIT: Duration = Duration::from_secs(30 * 60);

#[derive(Default, Clone)]
struct State {
    held: bool,
    /// Who started it: "user" (Take over button) or "ghost" (hand_to_user).
    by: String,
    reason: String,
    since: i64,
    /// Control came back; the next desktop action must look first.
    stale: bool,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn wake() -> &'static Notify {
    static N: OnceLock<Notify> = OnceLock::new();
    N.get_or_init(Notify::new)
}

pub fn status() -> Value {
    let s = state().lock().unwrap_or_else(|p| p.into_inner()).clone();
    json!({ "held": s.held, "by": s.by, "reason": s.reason, "since": s.since })
}

/// The user takes the controls (or Ghost hands them over).
pub fn start(by: &str, reason: &str) -> Value {
    {
        let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
        if !s.held {
            s.since = unix_ms();
        }
        s.held = true;
        s.by = by.to_owned();
        s.reason = reason.to_owned();
    }
    status()
}

/// Control goes back to Ghost; its next desktop action looks before acting.
pub fn end() -> Value {
    {
        let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
        if s.held {
            s.stale = true;
        }
        s.held = false;
        s.by.clear();
        s.reason.clear();
    }
    wake().notify_waiters();
    status()
}

pub fn held() -> bool {
    state().lock().unwrap_or_else(|p| p.into_inner()).held
}

/// Tests here and in input_lock share this state: they run one at a time.
#[cfg(test)]
pub static TEST_SERIAL: Mutex<()> = Mutex::new(());

/// Tools that move the pointer, type, or drive native windows.
pub fn drives_input(tool: &str, input: &Value) -> bool {
    match tool {
        "desktop" => super::hands::drives_input(input),
        "window_control" | "app_close" | "app_launch" | "cli_anything" | "focus_window"
        | "place_window" => true,
        _ => false,
    }
}

async fn fresh_look() -> (String, Option<Image>) {
    match tokio::task::spawn_blocking(|| super::computer::screenshot(None)).await {
        Ok(Ok((img, text))) => (text, Some(img)),
        _ => ("(no screenshot could be taken)".to_owned(), None),
    }
}

async fn wait_for_handback(ctx: &RunCtx) -> Result<()> {
    let deadline = tokio::time::Instant::now() + MAX_WAIT;
    while held() {
        let notified = wake().notified();
        if !held() {
            break;
        }
        tokio::select! {
            _ = notified => {}
            _ = ctx.cancel.cancelled() => bail!("stopped by the user"),
            _ = tokio::time::sleep_until(deadline) => bail!("the user kept control for over 30 minutes; stopping this step"),
            // Re-check now and then in case a wake-up was missed.
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }
    Ok(())
}

/// One desktop action at a time: two agents (or two parallel calls) moving the same
/// mouse at once is how clicks land in the wrong place.
pub fn input_turn() -> &'static tokio::sync::Mutex<()> {
    static L: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    L.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// Desktop actions of the user's conversation waiting or running now.
static FRONT_BUSY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// When the user's conversation last finished a desktop action.
static FRONT_LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
/// How long after the conversation acted a worker keeps its hands off the screen: the
/// conversation's next step (read, then act) usually follows within this.
const FRONT_QUIET: Duration = Duration::from_secs(4);
/// The longest a worker waits for its turn before it is told to try later.
const WORKER_MAX_WAIT: Duration = Duration::from_secs(25);

/// Held while a desktop action of the user's conversation waits or runs.
pub struct FrontTurn(());

pub fn front_turn() -> FrontTurn {
    FRONT_BUSY.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    FrontTurn(())
}

impl Drop for FrontTurn {
    fn drop(&mut self) {
        *FRONT_LAST.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::time::Instant::now());
        FRONT_BUSY.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn front_active() -> bool {
    FRONT_BUSY.load(std::sync::atomic::Ordering::SeqCst) > 0
        || FRONT_LAST
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some_and(|t| t.elapsed() < FRONT_QUIET)
}

/// A background worker's desktop action waits while the user's conversation is acting.
pub async fn worker_waits_for_front(cancel: &tokio_util::sync::CancellationToken) -> Result<()> {
    let until = tokio::time::Instant::now() + WORKER_MAX_WAIT;
    while front_active() {
        if tokio::time::Instant::now() >= until {
            bail!("the user's conversation is using the mouse and keyboard right now, so nothing was done. Do work that needs no screen meanwhile, then try again.");
        }
        tokio::select! {
            _ = cancel.cancelled() => bail!("stopped by the user"),
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    }
    Ok(())
}

/// Before a desktop action: wait while the user has control; after a handback,
/// return a fresh look instead of acting blind. `Some` means "not done; re-plan".
pub async fn gate(
    ctx: &RunCtx,
    tool: &str,
    input: &Value,
) -> Result<Option<(String, Option<Image>)>> {
    if !drives_input(tool, input) {
        return Ok(None);
    }
    if held() {
        ctx.sink
            .line("· You have the controls — Ghost is waiting until you hand them back");
        wait_for_handback(ctx).await?;
    }
    let was_stale = {
        let mut s = state().lock().unwrap_or_else(|p| p.into_inner());
        std::mem::replace(&mut s.stale, false)
    };
    if !was_stale {
        return Ok(None);
    }
    let (text, image) = fresh_look().await;
    Ok(Some((
        format!(
            "Not done: the user had control of the mouse and keyboard, so the screen may have changed. \
             This is the screen now: {text}\nLook at it, then decide the next action again."
        ),
        image,
    )))
}

/// Ghost asks the user to take over (sign-in, CAPTCHA, a choice only they can make)
/// and waits until they hand back; returns what the screen shows then.
pub async fn hand_to_user(ctx: &RunCtx, reason: &str) -> Result<(String, Option<Image>)> {
    let st = start("ghost", reason);
    ctx.sink.takeover(&st);
    ctx.sink.notify("Ghost needs you for a moment", reason);
    ctx.sink.line(&format!(
        "· Handed the controls to you: {reason}. Press “Give back” when you're done."
    ));
    let waited = wait_for_handback(ctx).await;
    // Whatever happened, Ghost does not keep the user's controls locked.
    if held() {
        ctx.sink.takeover(&end());
    }
    waited?;
    state().lock().unwrap_or_else(|p| p.into_inner()).stale = false;
    let (text, image) = fresh_look().await;
    Ok((
        format!("The user handed control back. The screen now: {text}"),
        image,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_input_tools_wait_and_handback_marks_stale() {
        let _one_at_a_time = TEST_SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        assert!(drives_input(
            "desktop",
            &json!({"action": "act", "steps": [{"do": "click", "id": 3}]})
        ));
        assert!(drives_input(
            "desktop",
            &json!({"action": "click_at", "x": 1, "y": 2})
        ));
        assert!(!drives_input("desktop", &json!({"action": "read"})));
        assert!(!drives_input("screen_capture", &json!({})));
        assert!(!drives_input("read_file", &json!({})));
        start("user", "");
        assert!(held());
        end();
        assert!(!held());
        assert!(state().lock().unwrap().stale);
        state().lock().unwrap().stale = false;
    }
}
