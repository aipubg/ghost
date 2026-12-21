//! Asynchronous input monitoring using `device_query` for Ghost.
//!
//! Tracks real-time keyboard and mouse events in the background, maintaining
//! an asynchronous stream of activity events, calculating user idle time,
//! and providing real-time system activity awareness to the agent.

use device_query::{DeviceQuery, DeviceState, Keycode};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{Arc, RwLock};
use std::time::Instant;

/// High-level input activity snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputSnapshot {
    pub active_keys: Vec<String>,
    pub mouse_pos: (i32, i32),
    pub mouse_buttons: Vec<bool>, // [left, right, middle, ...]
    pub idle_seconds: f64,
    pub is_user_active: bool,
    pub recent_activity_count: usize,
}

/// An entry in the real-time activity log stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputActivityEvent {
    pub timestamp_ms: u64,
    pub description: String,
}

struct MonitorState {
    last_activity: Instant,
    last_mouse_pos: (i32, i32),
    last_keys: HashSet<Keycode>,
    last_buttons: Vec<bool>,
    recent_events: Vec<InputActivityEvent>,
}

static MONITOR: Lazy<Arc<RwLock<MonitorState>>> = Lazy::new(|| {
    Arc::new(RwLock::new(MonitorState {
        last_activity: Instant::now(),
        last_mouse_pos: (0, 0),
        last_keys: HashSet::new(),
        last_buttons: vec![false; 5],
        recent_events: Vec::new(),
    }))
});

/// Start the asynchronous input monitoring background worker.
pub fn start_input_monitor() {
    std::thread::Builder::new()
        .name("ghost-input-monitor".into())
        .spawn(|| {
            let device_state = DeviceState::new();
            let interval = std::time::Duration::from_millis(30); // ~33 Hz polling

            loop {
                std::thread::sleep(interval);

                let current_keys: HashSet<Keycode> = device_state.get_keys().into_iter().collect();
                let mouse = device_state.get_mouse();
                let now = Instant::now();
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;

                let mut st = MONITOR.write().unwrap();

                // Check key transitions
                let pressed_names: Vec<String> = current_keys
                    .difference(&st.last_keys)
                    .map(|k| format!("{k:?}"))
                    .collect();

                if !pressed_names.is_empty() {
                    st.last_activity = now;
                    push_event(
                        &mut st.recent_events,
                        InputActivityEvent {
                            timestamp_ms: now_ms,
                            description: format!("Key press: {}", pressed_names.join("+")),
                        },
                    );
                }

                // Check mouse movement
                let (mx, my) = mouse.coords;
                let (last_mx, last_my) = st.last_mouse_pos;
                let dx = (mx - last_mx).abs();
                let dy = (my - last_my).abs();
                if dx > 4 || dy > 4 {
                    st.last_activity = now;
                    st.last_mouse_pos = (mx, my);
                }

                // Check mouse button presses
                for (btn_idx, &pressed) in mouse.button_pressed.iter().enumerate() {
                    let was_pressed = st.last_buttons.get(btn_idx).copied().unwrap_or(false);
                    if pressed && !was_pressed {
                        st.last_activity = now;
                        let btn_name = match btn_idx {
                            1 => "Left",
                            2 => "Right",
                            3 => "Middle",
                            idx => match idx {
                                4 => "X1",
                                5 => "X2",
                                _ => "Extra",
                            },
                        };
                        push_event(
                            &mut st.recent_events,
                            InputActivityEvent {
                                timestamp_ms: now_ms,
                                description: format!("Mouse click: {btn_name} at ({mx}, {my})"),
                            },
                        );
                    }
                }

                st.last_keys = current_keys;
                st.last_buttons = mouse.button_pressed;
            }
        })
        .expect("input monitor thread spawn");
}

fn push_event(events: &mut Vec<InputActivityEvent>, event: InputActivityEvent) {
    if events.len() >= 200 {
        events.remove(0);
    }
    events.push(event);
}

/// Query the current input state and user activity snapshot.
pub fn get_input_snapshot() -> InputSnapshot {
    let device_state = DeviceState::new();
    let keys = device_state.get_keys();
    let mouse = device_state.get_mouse();

    let st = MONITOR.read().unwrap();
    let idle_secs = st.last_activity.elapsed().as_secs_f64();
    let is_active = idle_secs < 5.0; // considered actively using machine if input within 5s

    InputSnapshot {
        active_keys: keys.into_iter().map(|k| format!("{k:?}")).collect(),
        mouse_pos: mouse.coords,
        mouse_buttons: mouse.button_pressed,
        idle_seconds: (idle_secs * 10.0).round() / 10.0,
        is_user_active: is_active,
        recent_activity_count: st.recent_events.len(),
    }
}

/// Retrieve the recent real-time activity stream log.
pub fn get_recent_activity(limit: usize) -> Vec<InputActivityEvent> {
    let st = MONITOR.read().unwrap();
    let take_count = limit.min(st.recent_events.len());
    st.recent_events
        .iter()
        .rev()
        .take(take_count)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_push_event_capacity_limit() {
        let mut events = Vec::new();
        for i in 0..250 {
            push_event(
                &mut events,
                InputActivityEvent {
                    timestamp_ms: i as u64,
                    description: format!("event_{i}"),
                },
            );
        }
        assert_eq!(events.len(), 200);
        assert_eq!(events.last().unwrap().description, "event_249");
        assert_eq!(events.first().unwrap().description, "event_50");
    }

    #[test]
    fn test_get_input_snapshot() {
        let snap = get_input_snapshot();
        assert!(snap.idle_seconds >= 0.0);
        assert!(snap.mouse_buttons.len() >= 2);
    }

    #[test]
    fn test_get_recent_activity_bounds() {
        let events = get_recent_activity(5);
        assert!(events.len() <= 5);
    }
}
