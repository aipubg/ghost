//! Real keyboard chords for `Input.dispatchKeyEvent` (GhostTab `namedKeyDefs`
//! and `dispatchKeyChord`, ported). Enter sends "\r" so forms submit the way
//! they do for a person.

use anyhow::{bail, Result};

pub const ALT: i64 = 1;
pub const CTRL: i64 = 2;
pub const META: i64 = 4;
pub const SHIFT: i64 = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct Chord {
    pub modifiers: i64,
    pub key: String,
    pub code: String,
    pub vk: i64,
    pub text: String,
    /// Editing commands Chrome runs for the shortcut (select all, paste, …).
    pub commands: Vec<&'static str>,
}

fn named(name: &str) -> Option<(&'static str, &'static str, i64, &'static str)> {
    Some(match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => ("Enter", "Enter", 13, "\r"),
        "tab" => ("Tab", "Tab", 9, "\t"),
        "escape" | "esc" => ("Escape", "Escape", 27, ""),
        "backspace" => ("Backspace", "Backspace", 8, ""),
        "delete" | "del" => ("Delete", "Delete", 46, ""),
        "space" | "spacebar" => (" ", "Space", 32, " "),
        "arrowup" | "up" => ("ArrowUp", "ArrowUp", 38, ""),
        "arrowdown" | "down" => ("ArrowDown", "ArrowDown", 40, ""),
        "arrowleft" | "left" => ("ArrowLeft", "ArrowLeft", 37, ""),
        "arrowright" | "right" => ("ArrowRight", "ArrowRight", 39, ""),
        "home" => ("Home", "Home", 36, ""),
        "end" => ("End", "End", 35, ""),
        "pageup" => ("PageUp", "PageUp", 33, ""),
        "pagedown" => ("PageDown", "PageDown", 34, ""),
        "insert" => ("Insert", "Insert", 45, ""),
        "shift" => ("Shift", "ShiftLeft", 16, ""),
        "control" | "ctrl" => ("Control", "ControlLeft", 17, ""),
        "alt" => ("Alt", "AltLeft", 18, ""),
        "meta" | "cmd" | "win" => ("Meta", "MetaLeft", 91, ""),
        _ => return None,
    })
}

fn modifier(name: &str) -> Option<i64> {
    Some(match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => CTRL,
        "alt" | "option" => ALT,
        "shift" => SHIFT,
        "meta" | "cmd" | "command" | "win" | "super" => META,
        _ => return None,
    })
}

/// Parse "Enter", "ctrl+a", "Shift+Tab", "F5", "a".
pub fn parse(combo: &str) -> Result<Chord> {
    let combo = combo.trim();
    if combo.is_empty() {
        bail!("no key given");
    }
    let (mods, key) = match combo.len() > 1 && combo.ends_with('+') {
        true => (&combo[..combo.len() - 1], "+"),
        false => match combo.rsplit_once('+') {
            Some((m, k)) => (m, k),
            None => ("", combo),
        },
    };
    let mut modifiers = 0;
    for m in mods.split('+').map(str::trim).filter(|m| !m.is_empty()) {
        modifiers |=
            modifier(m).ok_or_else(|| anyhow::anyhow!("unknown modifier {m:?} in {combo:?}"))?;
    }
    let key = if key.len() > 1 { key.trim() } else { key };
    let (k, code, vk, mut text) = if let Some((k, c, v, t)) = named(key) {
        (k.to_owned(), c.to_owned(), v, t.to_owned())
    } else if let Some(n) = key
        .strip_prefix(['f', 'F'])
        .and_then(|n| n.parse::<i64>().ok())
        .filter(|n| (1..=12).contains(n))
    {
        (format!("F{n}"), format!("F{n}"), 111 + n, String::new())
    } else if key.chars().count() == 1 {
        let c = key.chars().next().unwrap();
        let shifted = modifiers & SHIFT != 0;
        if c.is_ascii_alphabetic() {
            let up = c.to_ascii_uppercase();
            let shown = if shifted { up } else { c.to_ascii_lowercase() };
            (
                shown.to_string(),
                format!("Key{up}"),
                up as i64,
                shown.to_string(),
            )
        } else if c.is_ascii_digit() {
            (c.to_string(), format!("Digit{c}"), c as i64, c.to_string())
        } else {
            (c.to_string(), String::new(), 0, c.to_string())
        }
    } else {
        bail!("unknown key {key:?}; use names like Enter, Tab, Escape, ArrowDown, F5, or a single character");
    };
    if modifiers & (CTRL | ALT | META) != 0 {
        text.clear();
    }
    let mut commands = vec![];
    if modifiers & (CTRL | META) != 0 && modifiers & ALT == 0 {
        let shift = modifiers & SHIFT != 0;
        match (k.to_ascii_lowercase().as_str(), shift) {
            ("a", false) => commands.push("selectAll"),
            ("c", false) => commands.push("copy"),
            ("x", false) => commands.push("cut"),
            ("v", false) => commands.push("paste"),
            ("z", false) => commands.push("undo"),
            ("y", false) | ("z", true) => commands.push("redo"),
            _ => {}
        }
    }
    Ok(Chord {
        modifiers,
        key: k,
        code,
        vk,
        text,
        commands,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords() {
        let enter = parse("Enter").unwrap();
        assert_eq!(
            (enter.vk, enter.text.as_str(), enter.modifiers),
            (13, "\r", 0)
        );
        let sa = parse("ctrl+a").unwrap();
        assert_eq!(
            (sa.modifiers, sa.vk, sa.text.as_str(), sa.commands.clone()),
            (CTRL, 65, "", vec!["selectAll"])
        );
        assert_eq!(parse("Shift+Tab").unwrap().modifiers, SHIFT);
        assert_eq!(parse("F5").unwrap().vk, 116);
        assert_eq!(parse("shift+a").unwrap().text, "A");
        assert_eq!(parse("ctrl+shift+z").unwrap().commands, vec!["redo"]);
        assert_eq!(parse("ctrl++").unwrap().key, "+");
        assert!(parse("hyper+x").is_err());
        assert!(parse("NotAKey").is_err());
    }
}
