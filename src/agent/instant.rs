//! Instant commands: short requests done at once, with no model call ("scroll down",
//! "next tab", "go back", "press ctrl+t", "type hello", "open chrome", "again").
//!
//! The grammar and its rules come from freefall's instant commands (MIT): an exact phrasing
//! matches, anything longer or task-like ("open the settings and turn on dark mode", "type a
//! reply to Anna") goes to the model as before, and browser shortcuts (find, back, forward,
//! reload, new tab) run only when a browser is in front, since the same keys mean something
//! else elsewhere. Ghost adds Hinglish and Hindi ("neeche scroll karo", "agla tab", "wapas
//! jao", "thoda aur", "chrome kholo") and runs every match through its own tools, so the
//! takeover gate, focus checks and pointer checks apply exactly as for a model's action.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};

/// "again" and "a little more" repeat a scroll this long after it.
const REPEAT_WINDOW: Duration = Duration::from_secs(15);
/// Wheel notches for a plain "scroll down" (a notch is 3 lines).
const DEFAULT_NOTCHES: i64 = 3;
const MAX_NOTCHES: i64 = 30;
const MAX_TYPE_CHARS: usize = 200;
const MAX_OPEN_CHARS: usize = 60;

#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    /// Wheel notches at the pointer: positive is down.
    Scroll(i64),
    /// Page Up / Page Down, `n` times: positive is down.
    Page(i64),
    Press(String),
    Type(String),
    /// At the pointer: button and count.
    Click(&'static str, u32),
    Open(String),
}

static LAST_SCROLL: Mutex<Option<(Instant, i64)>> = Mutex::new(None);

/// Courtesy around the request, in English and Hinglish.
static POLITE_HEAD: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(?:(?:please|pls|plz|hey ghost|ghost|can you|could you|zara|jara|jaldi)[,\s]+)+",
    )
    .unwrap()
});
static POLITE_TAIL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:[,\s]+(?:please|pls|plz|karo|kar do|kardo|kar dijiye|kijiye|kijie|karna|na|yaar|jaldi))+$").unwrap()
});
/// Words that make a phrase a task for the model (English, and Hinglish joiners).
static TASKY: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(?:and|then|in|into|on|onto|to|with|for|from|at|about|after|before|until|so|that|which|if|aur|phir|fir|mein|me|pe|par|se|ko|ke|ki|ka|jisme|jab|agar)\b|[,;:!?]").unwrap()
});
static ARTICLE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^(?:a|an|the|my|some|this|that|new|mera|meri|ek)\b").unwrap());
static OPEN_NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[\w .'&+~/-]+$").unwrap());

static SCROLL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(?P<little>(?:thoda|zara)\s+(?:sa\s+)?)?(?:scroll\s+)?(?P<dir>up|down|upar|uper|oopar|neeche|niche|nichhe)(?:\s+scroll)?(?:\s+(?:by\s+)?(?P<n>\d{1,3})(?:\s+(?:times|notches|steps|lines|baar|bar))?|\s+(?P<word>a\s+(?:little\s+)?bit|a\s+little|a\s+lot|more|thoda|thoda\s+sa|bahut|zyada|jyada))?$",
    )
    .unwrap()
});
static PAGE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(?:(?:scroll|go|move)\s+(up|down)\s+(?:by\s+)?(?:(a|one|two|three|four|five|\d{1,2})\s+(?:full\s+|whole\s+)?)?(?:page|screen)s?|page\s+(up|down)|(ek\s+)?page\s+(neeche|niche|upar|uper))$").unwrap()
});
static TAB: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(?:(?:go|switch)\s+to\s+)?(?:the\s+)?(next|previous|prev|agla|agle|pichla|pichhla|pichle|pichhle)\s+tab(?:\s+(?:pe|par)\s+(?:jao|chalo))?$").unwrap()
});
static ZOOM: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^zoom\s+(in|out)$").unwrap());
static CLICK: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(?:(double|right)[\s-]+)?click(?:\s+(?:here|there|it|that|yahan|wahan))?$")
        .unwrap()
});
static REPEAT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(?:(again|once\s+more|one\s+more\s+time|keep\s+going|keep\s+scrolling|scroll\s+more|more|phir\s+se|fir\s+se|dobara|dubara|ek\s+baar\s+aur|aur)|((?:a\s+)?(?:little|tiny|bit)(?:\s+bit)?\s+more|thoda\s+(?:sa\s+)?aur))$").unwrap()
});

/// Browser shortcuts: (exact phrasing, keys). Only with a browser in front.
static BROWSER_KEYS: Lazy<Vec<(Regex, &'static str)>> = Lazy::new(|| {
    [
        (r"find|find\s+(?:on|in)\s+(?:this\s+|the\s+)?page|(?:open|show)\s+(?:the\s+)?find(?:\s+bar)?|search\s+(?:on\s+)?(?:this|the)\s+page", "ctrl+f"),
        (r"(?:go\s+)?back|go\s+back\s+a\s+page|wapas|vapas|wapas\s+jao|vapas\s+jao|peeche\s+jao|pichhe\s+jao", "alt+left"),
        (r"go\s+forward|aage\s+jao", "alt+right"),
        (r"(?:reload|refresh)(?:\s+(?:the|this)\s+page)?|page\s+(?:reload|refresh)", "f5"),
        (r"(?:open\s+)?(?:a\s+)?new\s+tab|naya\s+tab(?:\s+kholo)?|nayi\s+tab(?:\s+kholo)?", "ctrl+t"),
        (r"close\s+(?:this\s+|the\s+)?tab|tab\s+band", "ctrl+w"),
    ]
    .into_iter()
    .map(|(rx, keys)| (Regex::new(&format!("(?i)^(?:{rx})$")).unwrap(), keys))
    .collect()
});
static UNDO: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(?:undo(?:\s+(?:that|it|this))?|wapas\s+lao|undo\s+karo)$").unwrap()
});

fn browser(app: &str) -> bool {
    let name = app.trim().to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    matches!(
        name,
        "chrome"
            | "msedge"
            | "firefox"
            | "brave"
            | "opera"
            | "vivaldi"
            | "arc"
            | "chromium"
            | "thorium"
            | "librewolf"
            | "waterfox"
            | "floorp"
            | "zen"
            | "yandex"
            | "whale"
            | "comet"
    )
}

/// Devanagari forms of the commonest words, turned into the Roman ones matched below.
fn romanize_common(s: &str) -> String {
    [
        ("स्क्रॉल", "scroll"),
        ("नीचे", "neeche"),
        ("ऊपर", "upar"),
        ("अगला", "agla"),
        ("अगले", "agle"),
        ("पिछला", "pichla"),
        ("पिछले", "pichle"),
        ("टैब", "tab"),
        ("वापस", "wapas"),
        ("जाओ", "jao"),
        ("रिफ्रेश", "refresh"),
        ("करो", "karo"),
        ("खोलो", "kholo"),
        ("थोड़ा", "thoda"),
        ("और", "aur"),
        ("फिर से", "phir se"),
        ("दोबारा", "dobara"),
        ("क्लिक", "click"),
        ("नया", "naya"),
    ]
    .iter()
    .fold(s.to_owned(), |acc, (hi, en)| acc.replace(hi, en))
}

fn quoted(s: &str) -> Option<&str> {
    let s = s.trim();
    let mut c = s.chars();
    let (first, last) = (c.next()?, s.chars().last()?);
    let pair = matches!(
        (first, last),
        ('"', '"') | ('\'', '\'') | ('“', '”') | ('“', '“')
    );
    (s.chars().count() >= 2 && pair).then(|| &s[first.len_utf8()..s.len() - last.len_utf8()])
}

/// The instant command `text` asks for, or None (it goes to the model). `app` is the app in
/// front (process name); `now` dates "again".
pub fn matches(text: &str, app: &str, now: Instant) -> Option<Intent> {
    let raw = text.trim();
    if raw.is_empty() || raw.contains('\n') || raw.chars().count() > MAX_TYPE_CHARS + 16 {
        return None;
    }
    let polite = |t: &str| {
        let t = POLITE_HEAD.replace(t.trim(), "").to_string();
        POLITE_TAIL.replace(t.trim(), "").trim().to_owned()
    };
    let request = polite(raw);
    let request = request.as_str();

    // type "…" / likho "…": the text exactly as given.
    if let Some(rest) = strip_verb(request, &["type", "likho", "type karo"]) {
        let body = match quoted(rest) {
            Some(q) => q.to_owned(),
            // Unquoted: literal text only when it does not read like a task.
            None if ARTICLE.is_match(rest) || TASKY.is_match(rest) => return None,
            None => rest.to_owned(),
        };
        if body.is_empty()
            || body.chars().count() > MAX_TYPE_CHARS
            || body.chars().any(char::is_control)
        {
            return None;
        }
        return Some(Intent::Type(body));
    }

    let s = polite(&romanize_common(request).replace('’', "'"));
    let s = s.trim_end_matches(['.', '!', ' ', '।']).trim().to_owned();
    let low = s.to_lowercase();
    // Before `open`: "open a new tab" is the browser's, not an app called "new tab".
    if let Some((_, keys)) = BROWSER_KEYS.iter().find(|(rx, _)| rx.is_match(&low)) {
        // Elsewhere these keys do something else (F5 runs code, Alt+Left moves words).
        return browser(app).then(|| Intent::Press((*keys).to_owned()));
    }
    // Hinglish puts the verb last: "chrome kholo", "chrome open karo".
    let open_name = strip_verb(&s, &["open", "kholo", "launch", "start"])
        .map(str::to_owned)
        .or_else(|| {
            ["kholo", "khol do", "open", "chalu"].iter().find_map(|v| {
                s.to_lowercase()
                    .strip_suffix(&format!(" {v}"))
                    .map(|n| s[..n.len()].to_owned())
            })
        });
    if let Some(name) = open_name {
        let name = Regex::new(r"(?i)^(?:the|my)\s+")
            .unwrap()
            .replace(name.trim(), "")
            .to_string();
        let name = Regex::new(r"(?i)\s+(?:app|application|folder)$")
            .unwrap()
            .replace(&name, "")
            .to_string();
        let low = name.to_lowercase();
        let ok = !name.is_empty()
            && name.chars().count() <= MAX_OPEN_CHARS
            && name.split_whitespace().count() <= 4
            && OPEN_NAME.is_match(&name)
            && !ARTICLE.is_match(&name)
            && !TASKY.is_match(&name)
            && ![
                "tab",
                "window",
                "it",
                "this",
                "that",
                "up",
                "new tab",
                "a new tab",
                "naya tab",
            ]
            .contains(&low.as_str());
        return ok.then(|| Intent::Open(name));
    }

    if UNDO.is_match(&low) {
        return Some(Intent::Press("ctrl+z".into()));
    }
    if let Some(m) = SCROLL.captures(&low) {
        let down = matches!(&m["dir"], "down" | "neeche" | "niche" | "nichhe");
        let notches = if let Some(n) = m.name("n") {
            let n: i64 = n.as_str().parse().ok()?;
            if !(1..=MAX_NOTCHES).contains(&n) {
                return None;
            }
            n
        } else if m.name("little").is_some() {
            1
        } else if let Some(w) = m.name("word") {
            let w = w.as_str();
            if ["lot", "bahut", "zyada", "jyada"]
                .iter()
                .any(|k| w.contains(k))
            {
                8
            } else if w == "more" {
                DEFAULT_NOTCHES
            } else {
                1
            }
        } else {
            DEFAULT_NOTCHES
        };
        return Some(Intent::Scroll(if down { notches } else { -notches }));
    }
    if let Some(m) = PAGE.captures(&low) {
        let dir = m
            .get(1)
            .or(m.get(3))
            .or(m.get(5))
            .map(|d| d.as_str())
            .unwrap_or("down");
        let down = matches!(dir, "down" | "neeche" | "niche");
        let n = match m.get(2).map(|n| n.as_str()) {
            None | Some("a" | "one") => 1,
            Some("two") => 2,
            Some("three") => 3,
            Some("four") => 4,
            Some("five") => 5,
            Some(d) => d.parse().ok().filter(|n| (1..=10).contains(n))?,
        };
        return Some(Intent::Page(if down { n } else { -n }));
    }
    if let Some(m) = TAB.captures(&low) {
        let next = matches!(&m[1], "next" | "agla" | "agle");
        return Some(Intent::Press(
            if next { "ctrl+tab" } else { "ctrl+shift+tab" }.into(),
        ));
    }
    if let Some(m) = ZOOM.captures(&low) {
        return Some(Intent::Press(
            if &m[1] == "in" { "ctrl+=" } else { "ctrl+-" }.into(),
        ));
    }
    if let Some(rest) = strip_verb(&s, &["press", "dabao"]) {
        let chord = Regex::new(r"(?i)^the\s+")
            .unwrap()
            .replace(rest, "")
            .to_string();
        let chord = Regex::new(r"(?i)\s+keys?$")
            .unwrap()
            .replace(&chord, "")
            .to_string();
        let words: Vec<&str> = chord
            .split(|c: char| c == '+' || c.is_whitespace())
            .filter(|w| !w.is_empty())
            .collect();
        if words.is_empty()
            || words.len() > 5
            || words.iter().any(|w| !super::ghost_gui::vk_known(w))
        {
            return None;
        }
        return Some(Intent::Press(words.join("+").to_lowercase()));
    }
    if let Some(m) = CLICK.captures(&low) {
        return Some(match m.get(1).map(|g| g.as_str()) {
            Some("double") => Intent::Click("left", 2),
            Some("right") => Intent::Click("right", 1),
            _ => Intent::Click("left", 1),
        });
    }
    if let Some(m) = REPEAT.captures(&low) {
        let (at, notches) = (*LAST_SCROLL.lock().unwrap_or_else(|p| p.into_inner()))?;
        if now
            .checked_duration_since(at)
            .is_none_or(|d| d > REPEAT_WINDOW)
        {
            return None;
        }
        let n = if m.get(2).is_some() {
            (notches.abs() / 2).max(1) * notches.signum()
        } else {
            notches
        };
        return Some(Intent::Scroll(n));
    }
    None
}

/// What follows one of `verbs` at the start ("open chrome" → "chrome").
fn strip_verb<'a>(s: &'a str, verbs: &[&str]) -> Option<&'a str> {
    let low = s.to_lowercase();
    verbs
        .iter()
        .find_map(|v| {
            let rest = low.strip_prefix(v)?;
            rest.starts_with(char::is_whitespace)
                .then(|| s[s.len() - rest.len()..].trim())
        })
        .filter(|r| !r.is_empty())
}

/// Ghost's own window is in front (the user typed into Ghost): keys would go to Ghost.
pub fn ghost_in_front() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
    }
    pid == std::process::id()
}

impl Intent {
    /// The Ghost tool that does it, so every safety check of that tool applies.
    pub fn tool(&self) -> (&'static str, Value) {
        match self {
            // All through `desktop`, the one way Ghost works other apps, on the app in front.
            Intent::Scroll(n) => (
                "desktop",
                json!({ "action": "act", "window": "front", "steps": [{ "do": "scroll", "direction": if *n > 0 { "down" } else { "up" }, "amount": n.abs() }] }),
            ),
            Intent::Page(n) => (
                "desktop",
                json!({ "action": "act", "window": "front", "steps": [{ "do": "key", "keys": if *n > 0 { "pagedown" } else { "pageup" }, "repeat": n.abs() }] }),
            ),
            Intent::Press(keys) => (
                "desktop",
                json!({ "action": "act", "window": "front", "steps": [{ "do": "key", "keys": keys }] }),
            ),
            // The user said to type it, so it goes where the cursor is, field or not.
            Intent::Type(text) => (
                "desktop",
                json!({ "action": "act", "window": "front", "steps": [{ "do": "type", "text": text, "anywhere": true }] }),
            ),
            Intent::Click(button, count) => {
                let (x, y) = super::ghost_gui::get_cursor_pos();
                (
                    "desktop",
                    json!({ "action": "click_at", "x": x, "y": y, "coord_space": "screen", "button": button, "double": *count == 2 }),
                )
            }
            Intent::Open(name) => ("open", json!({ "target": name })),
        }
    }

    /// Spoken and shown when it is done (Hinglish, like the rest of Ghost's voice).
    pub fn done(&self) -> String {
        match self {
            Intent::Scroll(n) if *n > 0 => "Neeche scroll kar diya.".into(),
            Intent::Scroll(_) => "Upar scroll kar diya.".into(),
            Intent::Page(n) if *n > 0 => "Page neeche kar diya.".into(),
            Intent::Page(_) => "Page upar kar diya.".into(),
            Intent::Press(k) => match k.as_str() {
                "ctrl+tab" => "Agle tab pe aa gaye.".into(),
                "ctrl+shift+tab" => "Pichle tab pe aa gaye.".into(),
                "alt+left" => "Wapas chale gaye.".into(),
                "alt+right" => "Aage chale gaye.".into(),
                "f5" => "Page refresh kar diya.".into(),
                "ctrl+t" => "Naya tab khol diya.".into(),
                "ctrl+w" => "Tab band kar diya.".into(),
                "ctrl+z" => "Undo kar diya.".into(),
                "ctrl+f" => "Find bar khol diya.".into(),
                "ctrl+=" => "Zoom in kar diya.".into(),
                "ctrl+-" => "Zoom out kar diya.".into(),
                other => format!("{other} daba diya."),
            },
            Intent::Type(t) => format!("Type kar diya ({} characters).", t.chars().count()),
            Intent::Click(_, 2) => "Double click kar diya.".into(),
            Intent::Click("right", _) => "Right click kar diya.".into(),
            Intent::Click(..) => "Click kar diya.".into(),
            Intent::Open(name) => format!("{name} khol diya."),
        }
    }

    /// After it ran: a scroll is remembered for "again" and "a little more".
    pub fn ran(&self, now: Instant) {
        if let Intent::Scroll(n) = self {
            *LAST_SCROLL.lock().unwrap_or_else(|p| p.into_inner()) = Some((now, *n));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(text: &str) -> Option<Intent> {
        matches(text, "notepad.exe", Instant::now())
    }

    #[test]
    fn short_requests_run_at_once_in_english_and_hinglish() {
        assert_eq!(m("scroll down"), Some(Intent::Scroll(3)));
        assert_eq!(m("Scroll up 5"), Some(Intent::Scroll(-5)));
        assert_eq!(m("please scroll down a bit"), Some(Intent::Scroll(1)));
        assert_eq!(m("neeche scroll karo"), Some(Intent::Scroll(3)));
        assert_eq!(m("thoda upar scroll kar do"), Some(Intent::Scroll(-1)));
        assert_eq!(m("upar scroll karo"), Some(Intent::Scroll(-3)));
        assert_eq!(m("scroll neeche bahut"), Some(Intent::Scroll(8)));
        assert_eq!(m("नीचे स्क्रॉल करो"), Some(Intent::Scroll(3)));
        assert_eq!(m("page down"), Some(Intent::Page(1)));
        assert_eq!(m("scroll down two pages"), Some(Intent::Page(2)));
        assert_eq!(m("next tab"), Some(Intent::Press("ctrl+tab".into())));
        assert_eq!(m("agla tab"), Some(Intent::Press("ctrl+tab".into())));
        assert_eq!(
            m("pichle tab pe jao"),
            Some(Intent::Press("ctrl+shift+tab".into()))
        );
        assert_eq!(m("zoom in"), Some(Intent::Press("ctrl+=".into())));
        assert_eq!(m("undo"), Some(Intent::Press("ctrl+z".into())));
        assert_eq!(m("press ctrl+t"), Some(Intent::Press("ctrl+t".into())));
        assert_eq!(
            m("press the enter key"),
            Some(Intent::Press("enter".into()))
        );
        assert_eq!(m("double click"), Some(Intent::Click("left", 2)));
        assert_eq!(m("right click here"), Some(Intent::Click("right", 1)));
        assert_eq!(
            m("type hello world"),
            Some(Intent::Type("hello world".into()))
        );
        assert_eq!(
            m("type \"see you at 5, ok\""),
            Some(Intent::Type("see you at 5, ok".into()))
        );
        assert_eq!(m("open chrome"), Some(Intent::Open("chrome".into())));
        assert_eq!(m("chrome kholo"), Some(Intent::Open("chrome".into())));
        assert_eq!(
            m("open the Downloads folder"),
            Some(Intent::Open("Downloads".into()))
        );
    }

    #[test]
    fn anything_longer_goes_to_the_model() {
        for text in [
            "open the settings and turn on dark mode",
            "type a reply to Anna",
            "chrome kholo aur youtube pe jao",
            "scroll down to the comments",
            "press the button that says save",
            "what time is it",
            "open new tab",
            "scroll down 99",
            "",
        ] {
            assert_eq!(m(text), None, "{text:?}");
        }
    }

    #[test]
    fn browser_keys_only_with_a_browser_in_front() {
        let now = Instant::now();
        assert_eq!(
            matches("go back", "chrome.exe", now),
            Some(Intent::Press("alt+left".into()))
        );
        assert_eq!(
            matches("wapas jao", "msedge.exe", now),
            Some(Intent::Press("alt+left".into()))
        );
        assert_eq!(
            matches("refresh karo", "firefox.exe", now),
            Some(Intent::Press("f5".into()))
        );
        assert_eq!(
            matches("naya tab kholo", "chrome.exe", now),
            Some(Intent::Press("ctrl+t".into()))
        );
        // In an editor F5 runs code and Alt+Left moves the cursor: the model decides there.
        assert_eq!(matches("reload", "code.exe", now), None);
        assert_eq!(matches("go back", "explorer.exe", now), None);
    }

    #[test]
    fn again_repeats_a_recent_scroll_and_a_little_more_halves_it() {
        let now = Instant::now();
        *LAST_SCROLL.lock().unwrap() = None;
        assert_eq!(
            matches("again", "chrome.exe", now),
            None,
            "nothing to repeat yet"
        );
        Intent::Scroll(6).ran(now);
        assert_eq!(matches("again", "chrome.exe", now), Some(Intent::Scroll(6)));
        assert_eq!(
            matches("phir se", "chrome.exe", now),
            Some(Intent::Scroll(6))
        );
        assert_eq!(
            matches("thoda aur", "chrome.exe", now),
            Some(Intent::Scroll(3))
        );
        assert_eq!(
            matches("a little more", "chrome.exe", now),
            Some(Intent::Scroll(3))
        );
        let later = now + Duration::from_secs(20);
        assert_eq!(matches("again", "chrome.exe", later), None, "too long ago");
        *LAST_SCROLL.lock().unwrap() = None;
    }

    #[test]
    fn each_intent_becomes_a_ghost_tool_call() {
        let (tool, args) = Intent::Scroll(-4).tool();
        let step = &args["steps"][0];
        assert_eq!(
            (
                tool,
                args["action"].as_str(),
                step["do"].as_str(),
                step["direction"].as_str(),
                step["amount"].as_i64()
            ),
            ("desktop", Some("act"), Some("scroll"), Some("up"), Some(4))
        );
        let (tool, args) = Intent::Open("chrome".into()).tool();
        assert_eq!((tool, args["target"].as_str()), ("open", Some("chrome")));
        assert_eq!(
            Intent::Press("ctrl+tab".into()).done(),
            "Agle tab pe aa gaye."
        );
    }
}
