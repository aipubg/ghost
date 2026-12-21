//! What Gemini must settle with the user before work goes to the background:
//! what is wanted, when it is finished, and what the workers may do. Nobody can be
//! asked in the middle of the night, so it is asked first. Checked in code, because
//! a voice model that is told to ask usually forgets.

use super::workmethod::{needs_deep_planning, words};

pub struct Permission {
    pub key: &'static str,
    /// Completes "May they …?"
    pub ask: &'static str,
    /// Single words (in any English ending), or phrases with a space.
    signs: &'static [&'static str],
}

pub const PERMISSIONS: &[Permission] = &[
    Permission {
        key: "sign_in",
        ask: "use the accounts you are signed in to in the browser",
        signs: &[
            "login", "signin", "inbox", "log in", "logged in", "logging in", "sign in", "signed in", "signing in", "my profile", "my account",
            "my accounts", "my dashboard", "my email", "my emails", "my mail", "my mails", "gmail", "mere account", "apne account", "mere mail",
            "लॉगिन", "लॉग इन", "साइन इन", "मेरे अकाउंट", "मेरा अकाउंट", "अपने अकाउंट", "मेरे मेल", "मेरी मेल", "इनबॉक्स", "जीमेल",
        ],
    },
    Permission {
        key: "create_account",
        ask: "sign up and create an account in your name",
        signs: &[
            "register", "registration", "signup", "sign up", "signing up", "create account", "create an account", "new account", "account banao",
            "रजिस्टर", "रजिस्ट्रेशन", "साइन अप", "अकाउंट बना",
        ],
    },
    Permission {
        key: "send",
        ask: "send, post or submit things in your name",
        signs: &[
            "send", "email", "mail", "post", "publish", "tweet", "reply", "submit", "upload", "apply for", "apply to", "bhejo", "bhej", "bhejna",
            "apply karo", "apply kar", "भेजो", "भेज", "भेजना", "भेजें", "पोस्ट", "मेल कर", "ईमेल कर", "सबमिट", "अप्लाई", "अपलोड",
        ],
    },
    Permission {
        key: "install",
        ask: "install programs on this PC",
        signs: &["install", "setup", "इंस्टॉल", "इंस्टाल"],
    },
    Permission {
        key: "delete",
        ask: "delete or remove things",
        signs: &[
            "delete", "remove", "uninstall", "wipe", "erase", "hatao", "hata do", "mitao", "mita do", "हटाओ", "हटा", "हटाना", "डिलीट", "मिटाओ", "मिटा", "मिटाना",
        ],
    },
    Permission {
        key: "pay",
        ask: "spend money, and up to how much",
        signs: &[
            "buy", "purchase", "pay", "payment", "order", "book", "booking", "subscribe", "kharido", "kharid", "खरीदो", "खरीद", "पेमेंट", "बुक", "ऑर्डर",
        ],
    },
    Permission {
        key: "security_test",
        ask: "run security tests; on exactly which targets, and are they in the program's scope and allowed by its rules",
        signs: &[
            "bounty", "pentest", "penetration", "vulnerability", "vulnerabilities", "exploit", "nmap", "nuclei", "hack", "bugbounty", "बाउंटी", "हैक",
        ],
    },
];

/// Words that say the next thing is done by somebody: "then order", "please post".
const LEADS: &[&str] = &[
    "and",
    "then",
    "to",
    "please",
    "also",
    "or",
    "will",
    "should",
    "must",
    "can",
    "could",
    "may",
    "auto",
    "automatically",
    "not",
    "don't",
    "dont",
    "never",
];

/// What looks like a sign but is something else: "in order to", "read the book", "a blog post".
fn only_a_noun(w: &[String], i: usize) -> bool {
    let at = |d: i64| {
        usize::try_from(i as i64 + d)
            .ok()
            .and_then(|k| w.get(k))
            .map(String::as_str)
            .unwrap_or("")
    };
    let led = i == 0 || LEADS.contains(&at(-1));
    let told = |d: i64| {
        matches!(
            at(d),
            "karo"
                | "kar"
                | "karna"
                | "karke"
                | "kardo"
                | "करो"
                | "कर"
                | "करना"
                | "करके"
                | "करें"
                | "कीजिए"
        )
    };
    match w[i].as_str() {
        "order" | "orders" => {
            matches!(
                at(-1),
                "in" | "alphabetical"
                    | "sort"
                    | "sorted"
                    | "ascending"
                    | "descending"
                    | "right"
                    | "same"
                    | "this"
                    | "that"
                    | "random"
                    | "reverse"
                    | "which"
            ) || matches!(at(1), "of" | "by" | "to")
                || (w[i] == "orders" && !led)
        }
        "book" | "books" => {
            !(told(1)
                || (led && w[i] == "book")
                || matches!(
                    at(1),
                    "ticket" | "tickets" | "flight" | "flights" | "hotel" | "me" | "my"
                ))
        }
        "post" | "posts" => !(told(1) || (led && w[i] == "post")),
        "mail" | "mails" | "email" | "emails" => {
            !(told(1)
                || (led
                    && !w[i].ends_with('s')
                    && !matches!(
                        at(1),
                        "address" | "addresses" | "id" | "ids" | "list" | "lists"
                    )))
        }
        "reply" => matches!(at(1), "with" | "in" | "as" | "only"),
        "pay" => at(1) == "attention",
        "upload" => matches!(at(1), "date" | "dates" | "speed" | "time"),
        "remove" | "removed" | "removing" => (1..=3).any(|d| {
            matches!(
                at(d),
                "duplicate"
                    | "duplicates"
                    | "background"
                    | "backgrounds"
                    | "noise"
                    | "formatting"
                    | "whitespace"
                    | "watermark"
                    | "errors"
                    | "typos"
            )
        }),
        "setup" => !told(1) && matches!(at(-1), "the" | "a" | "my" | "this" | "current" | "best"),
        _ => false,
    }
}

/// "do not send", "without buying", "मत भेजना", "भेजना नहीं".
fn ruled_out(w: &[String], i: usize) -> bool {
    let before = w[i.saturating_sub(4)..i]
        .iter()
        .rev()
        // "don't wait, then send it": the no belongs to what stands before the break.
        .take_while(|x| {
            !matches!(
                x.as_str(),
                "then" | "but" | "and" | "phir" | "फिर" | "लेकिन" | "और" | "aur"
            )
        })
        .any(|x| {
            matches!(
                x.as_str(),
                "not"
                    | "don't"
                    | "dont"
                    | "doesn't"
                    | "never"
                    | "without"
                    | "no"
                    | "avoid"
                    | "cannot"
                    | "mat"
                    | "bina"
                    | "मत"
                    | "बिना"
            )
        });
    let after = w[i + 1..w.len().min(i + 4)]
        .iter()
        .take_while(|x| {
            !matches!(
                x.as_str(),
                "then" | "but" | "and" | "phir" | "फिर" | "लेकिन" | "और" | "aur"
            )
        })
        .any(|x| matches!(x.as_str(), "mat" | "nahi" | "nahin" | "नहीं" | "मत"));
    before || after
}

/// `word` is `sign` in some English ending: sends, sending, submitted, deleting, replies.
fn is_form_of(word: &str, sign: &str) -> bool {
    if word == sign {
        return true;
    }
    if !sign.is_ascii() || sign.len() < 3 || !word.is_ascii() {
        return false;
    }
    ["s", "es", "d", "ed", "ing", "er"].iter().any(|end| {
        let Some(root) = word.strip_suffix(end) else {
            return false;
        };
        let b = root.as_bytes();
        root == sign
            || (matches!(*end, "ed" | "ing" | "er") && format!("{root}e") == sign)
            || (matches!(*end, "ed" | "ing")
                && b.len() > 3
                && b[b.len() - 1] == b[b.len() - 2]
                && &root[..root.len() - 1] == sign)
            || (matches!(*end, "es" | "ed")
                && root
                    .strip_suffix('i')
                    .is_some_and(|r| format!("{r}y") == sign))
    })
}

/// Where in the words a sign stands.
fn places(w: &[String], sign: &str) -> Vec<usize> {
    let parts: Vec<&str> = sign.split(' ').collect();
    if parts.len() > 1 {
        return w
            .windows(parts.len())
            .enumerate()
            .filter(|(_, x)| x.iter().zip(&parts).all(|(a, b)| a == b))
            .map(|(i, _)| i)
            .collect();
    }
    (0..w.len())
        .filter(|i| is_form_of(&w[*i], sign) && !only_a_noun(w, *i))
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct Handover {
    pub instruction: String,
    pub done_when: String,
    pub granted: Vec<String>,
    pub denied: Vec<String>,
    /// The user heard what was understood and agreed.
    pub confirmed: bool,
}

fn key(s: &str) -> String {
    s.trim().to_lowercase().replace([' ', '-'], "_")
}

impl Handover {
    fn settled(&self, k: &str) -> bool {
        let has = |l: &[String]| l.iter().any(|x| key(x) == k);
        has(&self.granted) || has(&self.denied) || self.granted.iter().any(|x| key(x) == "all")
    }

    /// Whether the instruction speaks of something: Some(false) when it only rules it out.
    fn speaks_of(&self, p: &Permission) -> Option<bool> {
        let w = words(&self.instruction.replace('’', "'"));
        let at: Vec<usize> = p.signs.iter().flat_map(|s| places(&w, s)).collect();
        (!at.is_empty()).then(|| at.iter().any(|i| !ruled_out(&w, *i)))
    }

    /// Permissions this work looks like it needs and nobody has answered yet.
    pub fn missing(&self) -> Vec<&'static Permission> {
        PERMISSIONS
            .iter()
            .filter(|p| !self.settled(p.key) && self.speaks_of(p) == Some(true))
            .collect()
    }

    /// What the instruction itself forbids ("do not send it") and the user did not grant.
    fn forbidden(&self) -> Vec<String> {
        let mut out = self.denied.clone();
        out.extend(
            PERMISSIONS
                .iter()
                .filter(|p| !self.settled(p.key) && self.speaks_of(p) == Some(false))
                .map(|p| p.key.to_owned()),
        );
        out
    }

    /// Err is what Gemini should do instead of starting.
    pub fn check(&self) -> Result<(), String> {
        if self.instruction.trim().is_empty() {
            return Err("NOT STARTED: `instruction` is empty.".into());
        }
        let missing = self.missing();
        let big = needs_deep_planning(&self.instruction);
        let unclear = big && (self.done_when.trim().is_empty() || !self.confirmed);
        if missing.is_empty() && !unclear {
            return Ok(());
        }
        let mut out = String::from("NOT STARTED yet. Talk to the user first, in one short go:\n");
        if unclear {
            out.push_str("- Say in one or two sentences what you understood and what the finished result will be, and ask if that is right.\n");
        }
        for p in &missing {
            out.push_str(&format!("- Ask: may they {}?  (key: {})\n", p.ask, p.key));
        }
        out.push_str(
            "Then call ghost_background_task again with the complete instruction, done_when, confirmed=true, and each key in `granted` or `denied` as the user answered. Never answer for the user.",
        );
        Err(out)
    }

    /// The instruction the workers get.
    pub fn brief(&self) -> String {
        let join = |l: &[String]| {
            let l: Vec<String> = l.iter().map(|s| key(s)).filter(|s| !s.is_empty()).collect();
            if l.is_empty() {
                "nothing special".to_owned()
            } else {
                l.join(", ")
            }
        };
        let mut out = self.instruction.trim().to_owned();
        if !self.done_when.trim().is_empty() {
            out.push_str(&format!("\n\nFinished when: {}", self.done_when.trim()));
        }
        out.push_str(&format!(
            "\n\n{ALLOWED}{}\n{FORBIDDEN}{}",
            join(&self.granted),
            join(&self.forbidden())
        ));
        out
    }
}

const ALLOWED: &str = "The user allowed: ";
const FORBIDDEN: &str = "The user did not allow: ";

/// Whether handed-over work may do `k`. None when the request was not handed over
/// this way (a typed chat request sets no limits).
pub fn allows(request: &str, k: &str) -> Option<bool> {
    let line = |p: &str| request.lines().rev().find_map(|l| l.strip_prefix(p));
    let allowed = line(ALLOWED)?;
    let has = |l: &str, k: &str| l.split(',').any(|x| x.trim() == k);
    if line(FORBIDDEN).is_some_and(|l| has(l, k)) {
        return Some(false);
    }
    Some(has(allowed, k) || has(allowed, "all"))
}

/// What the user was asked and said no to (not merely never asked about).
pub fn denied(request: &str, k: &str) -> bool {
    request
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix(FORBIDDEN))
        .is_some_and(|l| l.split(',').any(|x| x.trim() == k))
}

/// How the user's no reaches the workers.
pub const REFUSED: &str = "No, that is not allowed.";

/// Why a tool may not run in handed-over work. Only what the user said no to, and only
/// calls that plainly do it: a worker may miss a line in its brief, this does not.
pub fn refuses(request: &str, tool: &str, input: &serde_json::Value) -> Option<String> {
    if !request.contains(FORBIDDEN) {
        return None;
    }
    let said = || {
        ["command", "code", "input"]
            .iter()
            .filter_map(|k| input[*k].as_str())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let shell = matches!(tool, "run_shell" | "pty_terminal" | "run_python");
    let name = tool.to_lowercase();
    let named = |l: &[&str]| name.starts_with("mcp_") && name.split('_').any(|w| l.contains(&w));
    let runs = |l: &[&str]| {
        shell && {
            let c = said();
            l.iter().any(|x| {
                c.match_indices(x).any(|(i, _)| {
                    i == 0
                        || !c[..i].ends_with(|p: char| p.is_alphanumeric() || p == '-' || p == '_')
                })
            })
        }
    };
    let key = if matches!(tool, "social_post" | "social_schedule")
        || named(&["send", "post", "reply", "publish", "submit", "forward"])
        || runs(&["send-mailmessage", "smtplib"])
    {
        "send"
    } else if tool == "ghost_install_github"
        || runs(&[
            "winget install",
            "choco install",
            "scoop install",
            "pip install",
            "pip3 install",
            "npm install -g",
            "npm i -g",
            "msiexec",
            "install-package",
            "install-module",
        ])
    {
        "install"
    } else if tool == "recycle_path" || named(&["delete", "remove", "trash"]) {
        "delete"
    } else if named(&["pay", "order", "purchase", "checkout", "buy"]) {
        "pay"
    } else if runs(&[
        "nmap ",
        "nuclei ",
        "sqlmap",
        "ffuf ",
        "hydra ",
        "nikto",
        "masscan",
        "gobuster",
        "dirsearch",
        "wpscan",
        "feroxbuster",
    ]) {
        "security_test"
    } else {
        return None;
    };
    denied(request, key).then(|| {
        format!(
            "`{tool}` was not run: the user said no to `{key}` for this work. Do not try another way to do the same. Finish everything that does not need it, and name what was left out under NOT DONE."
        )
    })
}

/// How long Gemini waits for a tool before it gets the rest later. The conversation stands
/// still meanwhile, but an answer that comes after "still running" is an answer nobody hears.
pub fn wait_secs(tool: &str, drives_screen: bool) -> u64 {
    if drives_screen {
        return 45;
    }
    if matches!(tool, "ghost_install_github" | "cli_anything") || tool.starts_with("mcp_") {
        return 25;
    }
    let looks_up = is_heavy_tool(tool)
        || tool.starts_with("browser_")
        || matches!(
            tool,
            "app_launch"
                | "app_close"
                | "open"
                | "see_screen"
                | "screen_capture"
                | "desktop"
                | "list_dir"
                | "recall"
                | "focus_window"
                | "system_monitor"
                | "weather"
        );
    if looks_up {
        20
    } else {
        8
    }
}

/// What Gemini is told when a tool it no longer waited for has finished.
pub fn late_note(tool: &str, text: &str, is_error: bool) -> String {
    format!(
        "[RESULT of `{tool}`, which you started and which has {} now. If the user is still waiting for it, tell them the answer in your own words; it is not a request from them, and nothing has to be started again.]\n{}",
        if is_error { "FAILED" } else { "finished" },
        super::text::truncate_chars(text, 4_000)
    )
}

/// Tools that start long work of their own. Gemini hands such work over instead.
pub fn is_long_tool(name: &str) -> bool {
    matches!(
        name,
        "spawn_agents"
            | "team_run"
            | "autopilot_start"
            | "ghost_flow_start"
            | "ghost_sky_run"
            | "ghost_sky_extract"
            | "orchestration_resume"
    )
}

/// Tools that mean reading, searching or building rather than a quick action.
pub fn is_heavy_tool(name: &str) -> bool {
    matches!(
        name,
        "run_shell"
            | "run_python"
            | "pty_terminal"
            | "cli_anything"
            | "web_search"
            | "fetch_url"
            | "public_api_fetch"
            | "read_file"
            | "read_lines"
            | "search_files"
            | "write_file"
            | "replace_text"
            | "edit_lines"
            | "browser_text"
    )
}

/// How many heavy calls Gemini may make for one thing the user said.
pub const MAX_HEAVY_CALLS: usize = 5;

/// How many mouse, keyboard and window actions Gemini may make for one thing the user said.
/// More than this is not a slow success, it is the same thing not working again and again.
pub const MAX_SCREEN_CALLS: usize = 25;

pub fn not_working_note(tool: &str) -> String {
    format!(
        "`{tool}` was not run: {MAX_SCREEN_CALLS} mouse, keyboard and window actions for this one request have not got there. Stop trying. \
         Tell the user in one sentence what does not work, and ask whether to try another way or to pass it to the background workers (ghost_background_task)."
    )
}

pub fn too_long_note(tool: &str) -> String {
    format!(
        "`{tool}` was not run: this has become a long job, and long jobs are not yours. Stop here, tell the user you are passing it to the background workers, \
         and call ghost_background_task with what is wanted, what you already did and what is left."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(s: &str) -> Handover {
        Handover {
            instruction: s.into(),
            ..Default::default()
        }
    }
    fn keys(s: &str) -> Vec<&'static str> {
        h(s).missing().iter().map(|p| p.key).collect()
    }

    #[test]
    fn needed_permissions_are_found_in_hindi_and_english() {
        assert_eq!(
            keys("Log in to HackerOne and submit the report"),
            ["sign_in", "send"]
        );
        assert_eq!(keys("Hugging Face का bug bounty करो"), ["security_test"]);
        assert_eq!(keys("पुरानी files डिलीट कर दो"), ["delete"]);
        assert_eq!(keys("मम्मी को मेल भेज दो"), ["send"]);
        assert_eq!(
            keys("Install nuclei and register on Bugcrowd"),
            ["create_account", "install", "security_test"]
        );
        assert!(keys("summarise this article").is_empty());
        assert!(
            keys("a postcard facebook page").is_empty(),
            "whole words only"
        );
        // Every ending of the word.
        assert_eq!(
            keys("Keep deleting old logs after submitting the forms"),
            ["send", "delete"]
        );
        assert_eq!(
            keys("Try registering there, then keep paying the invoices"),
            ["create_account", "pay"]
        );
        assert_eq!(
            keys("amazon se charger order kar do aur report mail karo"),
            ["send", "pay"]
        );
        assert_eq!(keys("Find flights and book the cheapest"), ["pay"]);
    }

    #[test]
    fn words_that_only_look_like_a_permission_are_not_asked_about() {
        for s in [
            "Sort the photos in order of date",
            "Compare the plans in order to choose one",
            "Read the book and list its chapters",
            "Write a blog post about Rust",
            "Collect the email addresses on the page",
            "Reply with a table",
            "Remove duplicates from the list",
            "Pay attention to the footnotes",
            "Build a dashboard for the sales numbers",
            "Apply the dark theme to the page layout",
        ] {
            let got = keys(s);
            assert!(
                got.is_empty() || (s.starts_with("Apply") && got == ["send"]),
                "{s}: {got:?}"
            );
        }
    }

    #[test]
    fn what_the_instruction_forbids_is_not_asked_but_kept() {
        for (s, k) in [
            ("Draft the mail but do not send it", "send"),
            ("Compare phones without buying anything", "pay"),
            ("रिपोर्ट बनाओ पर भेजना नहीं", "send"),
            ("report banao, kuch bhi delete mat karna", "delete"),
            ("Don’t install anything, only read the README", "install"),
        ] {
            assert!(keys(s).is_empty(), "{s}: {:?}", keys(s));
            assert!(denied(&h(s).brief(), k), "{s}: {}", h(s).brief());
        }
        // Allowed in one place, forbidden in another: that has to be asked.
        assert_eq!(
            keys("Do not send the draft, then send the final report"),
            ["send"]
        );
    }

    #[test]
    fn a_no_holds_even_if_the_worker_overlooks_it() {
        use serde_json::json;
        let b = Handover {
            instruction: "List my mails".into(),
            granted: vec!["sign_in".into()],
            denied: vec!["send".into(), "install".into(), "security test".into()],
            ..Default::default()
        }
        .brief();
        assert!(refuses(&b, "mcp_gmail_send_email", &json!({}))
            .unwrap()
            .contains("send"));
        assert!(refuses(
            &b,
            "run_shell",
            &json!({"command": "python -m pip install requests"})
        )
        .is_some());
        assert!(refuses(&b, "run_shell", &json!({"command": "nmap -sV x.example"})).is_some());
        assert!(refuses(
            &b,
            "run_shell",
            &json!({"command": "Get-ChildItem .\\my-nmap -Recurse"})
        )
        .is_none());
        assert!(
            refuses(&b, "mcp_gmail_search", &json!({})).is_none()
                && refuses(&b, "recycle_path", &json!({})).is_none(),
            "never asked about is not a no"
        );
        assert!(refuses("typed in chat", "mcp_gmail_send_email", &json!({})).is_none());
    }

    #[test]
    fn a_slow_answer_still_arrives() {
        assert!(
            wait_secs("web_search", false) >= 20
                && wait_secs("desktop", true) == 45
                && wait_secs("desktop", false) == 20
                && wait_secs("remember", false) < 10
        );
        let n = late_note("web_search", &"x".repeat(9000), false);
        assert!(n.contains("finished") && n.chars().count() < 4_500);
        assert!(late_note("run_shell", "exit code 1", true).contains("FAILED"));
    }

    #[test]
    fn nothing_starts_until_the_user_has_answered() {
        let mut t = h("Research Hugging Face bug bounty and submit a report");
        let why = t.check().unwrap_err();
        assert!(
            why.contains("NOT STARTED")
                && why.contains("key: send")
                && why.contains("key: security_test")
        );
        t.granted = vec!["Security Test".into()];
        t.denied = vec!["send".into()];
        assert!(t.check().unwrap_err().contains("what you understood"));
        t.confirmed = true;
        assert!(t.check().is_err(), "still no finish line");
        t.done_when = "a written report".into();
        assert!(t.check().is_ok());
        assert!(h("").check().is_err());
        assert!(
            h("play some music").check().is_ok(),
            "small things are not slowed down"
        );
    }

    #[test]
    fn the_brief_carries_the_answers_and_limits_hold() {
        let t = Handover {
            instruction: "List my invitations".into(),
            done_when: "a list".into(),
            granted: vec!["sign_in".into()],
            denied: vec!["send".into()],
            confirmed: true,
        };
        let b = t.brief();
        assert!(b.contains("Finished when: a list"));
        assert_eq!(
            (allows(&b, "sign_in"), allows(&b, "send"), allows(&b, "pay")),
            (Some(true), Some(false), Some(false))
        );
        assert_eq!(allows("just a chat request", "pay"), None);
        let all = Handover {
            granted: vec!["all".into()],
            denied: vec!["pay".into()],
            ..t
        };
        assert_eq!(
            (allows(&all.brief(), "send"), allows(&all.brief(), "pay")),
            (Some(true), Some(false))
        );
    }
}
