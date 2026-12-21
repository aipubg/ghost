//! Small text, URL and hashing helpers shared by the agent modules.

use anyhow::{bail, Result};
use reqwest::Url;
use sha2::{Digest, Sha256};

/// Truncate to at most `max` characters on a char boundary (never panics on UTF-8).
pub fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        None => s.to_owned(),
        Some((idx, _)) => {
            let rest = s[idx..].chars().count();
            format!("{}… [truncated {rest} more characters]", &s[..idx])
        }
    }
}

/// The beginning of a text, at most `max` bytes and never in the middle of a letter.
pub fn head(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// One-line preview for progress lines.
pub fn preview(s: &str, max: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(max) {
        None => flat,
        Some((idx, _)) => format!("{}…", &flat[..idx]),
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Collapse whitespace and lowercase; used for dedupe, votes and monitors.
pub fn normalize(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn devanagari(c: char) -> bool {
    ('\u{0900}'..='\u{097F}').contains(&c) && !matches!(c, '\u{0964}' | '\u{0965}' | '\u{0970}')
}

/// Words that say nothing about what a text is about: English, Hindi, and Hindi in Latin letters.
fn small_word(w: &str) -> bool {
    const SMALL: &str = " the and for with that this what when where which from have your you are was were how can could please about into there their them then than some any all just but not its it is am be been do does did done has had will would should shall may might me my mine our ours us we he she his her they i a an of to in on at by or as if so up out no yes ok okay also very much more most now here again like want need give tell show make         hai hain ho hoon hu hun tha thi the ka ki ke ko se me mein main mai par pe aur ya bhi hi to toh na nahi nahin mat kya kyun kyu kaise kab kahan kaun kon kis kisi kuch koi yeh ye yah woh wo vo voh iska iski iske isko uska uski uske usko inko unko mera meri mere mujhe mujhko tera teri tere tum tumhara tumhe aap aapka aapki aapke hum hamara hame humein ab abhi phir fir bas sab sabhi ek do kar karo kare karke karna karne karta karti karte kiya kiye kijiye kariye raha rahi rahe gaya gayi gaye jao jaa ja jana de do dena diya dijiye le lo lena liya wala wali wale bata batao bolo bol dekho dekh chahiye sakte sakta sakti hota hoti hote hua hui hue lekin magar agar jab tab tak tha waisa aisa jaise         है हैं हो हूँ हूं था थी थे का की के को से में मैं पर पे और या भी ही तो ना न नहीं मत क्या क्यों क्यूँ कैसे कब कहाँ कहां कौन किस किसी कुछ कोई यह ये वह वो वे इस उस इसका इसकी इसके इसको उसका उसकी उसके उसको मेरा मेरी मेरे मुझे तुम तुम्हारा आप आपका आपकी आपके हम हमारा हमें अब अभी फिर बस सब सभी एक कर करो करके करना करने करता करती करते किया किए कीजिए रहा रही रहे गया गयी गई गए जाओ जा जाना दे दो देना दिया दीजिए ले लो लेना लिया वाला वाली वाले बता बताओ बोलो देखो चाहिए सकते सकता सकती होता होती होते हुआ हुई हुए लेकिन मगर अगर जब तब तक जैसे ऐसे ";
    // Whole words only: the list is padded with spaces.
    SMALL.contains(&format!(" {w} "))
}

/// The words a text is about, each once, in order. Vowel signs and halants stay in their words.
pub fn keywords(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in s.split(|c: char| !c.is_alphanumeric() && !devanagari(c)) {
        let w = w.to_lowercase();
        if w.is_empty()
            || w.chars().count() < 2 && !w.chars().all(|c| c.is_ascii_digit())
            || small_word(&w)
            || out.contains(&w)
        {
            continue;
        }
        out.push(w);
    }
    out
}

/// The consonants of a word, the same for both scripts: "editor" and "एडिटर" are both "dtr".
fn sound(w: &str) -> String {
    let mut out = String::new();
    let c: Vec<char> = w.chars().collect();
    let mut i = 0;
    let mut joined = false;
    while i < c.len() {
        let next = c.get(i + 1).copied().unwrap_or(' ');
        let nukta = next == '\u{093C}';
        let mut step = 1;
        let s = match c[i] {
            'क' | 'ख' | '\u{0958}' | '\u{0959}' => "k",
            'ग' | 'घ' | '\u{095A}' => "g",
            'च' | 'छ' => "c",
            'ज' | 'झ' | '\u{095B}' => "j",
            'ट' | 'ठ' | 'त' | 'थ' => "t",
            'ड' | 'ढ' if nukta => "r",
            '\u{095C}' | '\u{095D}' => "r",
            'ड' | 'ढ' | 'द' | 'ध' => "d",
            'ण' | 'न' | 'ङ' | 'ञ' | 'ं' | 'ँ' => "n",
            'प' => "p",
            'फ' | '\u{095E}' => "f",
            'ब' | 'भ' => "b",
            'म' => "m",
            'र' => "r",
            'ल' | 'ळ' => "l",
            'व' => "v",
            'श' | 'ष' | 'स' => "s",
            'c' if next == 'h' => {
                step = 2;
                "c"
            }
            'c' if next == 'k' => {
                step = 2;
                "k"
            }
            'c' if matches!(next, 'e' | 'i' | 'y') => "s",
            'c' | 'k' | 'q' => "k",
            'x' => "ks",
            'g' => "g",
            'j' | 'z' => "j",
            't' => "t",
            'd' => "d",
            'n' => "n",
            'p' if next == 'h' => {
                step = 2;
                "f"
            }
            'p' => "p",
            'f' => "f",
            'b' => "b",
            'm' => "m",
            'r' => "r",
            'l' => "l",
            'v' | 'w' => "v",
            's' => "s",
            d if d.is_ascii_digit() => {
                out.push(d);
                i += 1;
                continue;
            }
            // Vowels, h and y are written differently by everyone.
            _ => "",
        };
        // A doubled letter is one sound ("ss", "क्क"); the same one again after a vowel is not.
        if !s.is_empty() && !(joined && out.ends_with(s)) {
            out.push_str(s);
        }
        joined = match c[i] {
            '\u{094D}' => true,
            'h' => joined,
            x if x.is_ascii_alphabetic() => !s.is_empty(),
            _ => false,
        };
        i += step;
    }
    out
}

/// The same word: as written, in another ending ("invoice", "invoices"), or in the other script.
pub fn same_word(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (la, lb) = (a.chars().count(), b.chars().count());
    let shared = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    if shared >= 4 && shared + 1 >= la.min(lb) && la.abs_diff(lb) <= 3 {
        return true;
    }
    let hindi = |w: &str| w.chars().any(devanagari);
    let (sa, sb) = (sound(a), sound(b));
    if sa != sb {
        return false;
    }
    // Across scripts three consonants are enough; within Latin letters spellings of Hindi vary too.
    if hindi(a) != hindi(b) {
        sa.len() >= 3
    } else {
        sa.len() >= 4 && a.chars().next() == b.chars().next()
    }
}

/// How much of what the query is about each text is about, 0 to 1. A word that nearly every
/// text has counts for little.
pub fn relevance(query: &str, texts: &[&str]) -> Vec<f64> {
    let wanted = keywords(query);
    if wanted.is_empty() {
        return vec![0.0; texts.len()];
    }
    let found: Vec<Vec<bool>> = texts
        .iter()
        .map(|t| {
            let have = keywords(t);
            wanted
                .iter()
                .map(|w| have.iter().any(|h| same_word(w, h)))
                .collect()
        })
        .collect();
    let n = texts.len() as f64;
    let weight: Vec<f64> = (0..wanted.len())
        .map(|k| {
            let df = found.iter().filter(|f| f[k]).count() as f64;
            ((n + 1.0) / (df + 1.0)).ln() + 0.35
        })
        .collect();
    // A word found nowhere is not held against any of them in full.
    let total: f64 = (0..wanted.len())
        .map(|k| {
            if found.iter().any(|f| f[k]) {
                weight[k]
            } else {
                0.4
            }
        })
        .sum();
    found
        .iter()
        .map(|f| {
            (0..wanted.len())
                .filter(|k| f[*k])
                .map(|k| weight[k])
                .sum::<f64>()
                / total.max(0.1)
        })
        .collect()
}

/// The share of the query's words that a text has, 0 to 1. Unlike `relevance` it does not
/// depend on what else there is to choose from.
pub fn shared_words(query: &str, text: &str) -> f64 {
    let wanted = keywords(query);
    if wanted.is_empty() {
        return 0.0;
    }
    let have = keywords(text);
    wanted
        .iter()
        .filter(|w| have.iter().any(|h| same_word(w, h)))
        .count() as f64
        / wanted.len() as f64
}

/// Where the tags `<name …>` start, at or after `from`. `lower` is the page in small letters.
fn tags<'a>(lower: &'a str, name: &'a str, from: usize) -> impl Iterator<Item = usize> + 'a {
    lower[from..].match_indices(name).filter_map(move |(i, _)| {
        let at = from + i;
        let ended = !lower
            .as_bytes()
            .get(at + name.len())
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-');
        ended.then_some(at)
    })
}

/// Just past the closing tag of the element `name` that starts at `from`.
fn element_end(lower: &str, from: usize, name: &str) -> Option<usize> {
    let (open, close) = (format!("<{name}"), format!("</{name}"));
    let mut opened = tags(lower, &open, from + 1).peekable();
    let mut depth = 1;
    for end in tags(lower, &close, from) {
        while opened.next_if(|at| *at < end).is_some() {
            depth += 1;
        }
        depth -= 1;
        if depth == 0 {
            return lower[end..].find('>').map(|e| end + e + 1);
        }
    }
    None
}

/// The part of a page that its author marked as the content, without menus and footers in it.
/// None where nothing is marked.
pub fn main_html(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let role = || {
        let marked = regex::Regex::new(r#"<([a-z][a-z0-9]*)\s[^<>]*\brole\s*=\s*["']?main\b"#)
            .expect("role regex");
        marked
            .captures(&lower)
            .map(|c| (c.get(0).map_or(0, |m| m.start()), c[1].to_owned()))
    };
    let (start, name) = tags(&lower, "<main", 0)
        .next()
        .map(|at| (at, "main".to_owned()))
        .or_else(role)
        .or_else(|| {
            // Several articles are a list of them: none is the page's content.
            let mut articles = tags(&lower, "<article", 0);
            articles
                .next()
                .filter(|_| articles.next().is_none())
                .map(|at| (at, "article".to_owned()))
        })?;
    let end = element_end(&lower, start, &name)?;
    let mut out = String::with_capacity(end - start);
    let mut at = start;
    while at < end {
        let next = ["nav", "footer"]
            .into_iter()
            .filter_map(|n| {
                tags(&lower[..end], &format!("<{n}"), at)
                    .next()
                    .map(|i| (i, n))
            })
            .filter_map(|(i, n)| element_end(&lower[..end], i, n).map(|e| (i, e)))
            .min();
        match next {
            Some((from, to)) => {
                out.push_str(&html[at..from]);
                at = to;
            }
            None => {
                out.push_str(&html[at..end]);
                break;
            }
        }
    }
    Some(out)
}

/// Where the tag that starts at `i` ends: just past its `>`. A quoted attribute value may hold
/// `>` itself (Wikipedia keeps template JSON in `data-mw`), so quotes after `=` are skipped, as
/// a browser does; ending at the first `>` put that JSON into the page's text.
fn tag_close(html: &str, i: usize) -> Option<usize> {
    let b = html.as_bytes();
    let mut j = i + 1;
    let mut after_eq = false;
    while j < b.len() {
        match b[j] {
            b'>' => return Some(j + 1),
            b'=' => after_eq = true,
            q @ (b'"' | b'\'') if after_eq => {
                match html[j + 1..].find(q as char) {
                    Some(e) => j += e + 1,
                    None => return html[i..].find('>').map(|e| i + e + 1),
                }
                after_eq = false;
            }
            c if c.is_ascii_whitespace() => {}
            _ => after_eq = false,
        }
        j += 1;
    }
    None
}

/// Convert HTML to readable plain text (scripts/styles dropped, entities decoded).
pub fn html_to_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() / 3);
    let mut i = 0;
    let bytes = html.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if lower[i..].starts_with("<!--") {
                // A comment may hold whole tags, so the first `>` is not its end.
                match lower[i..].find("-->") {
                    Some(e) => i += e + 3,
                    None => break,
                }
                continue;
            }
            // "5 < 10" in the text is not the start of a tag.
            if !bytes
                .get(i + 1)
                .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'/' | b'!' | b'?'))
            {
                out.push('<');
                i += 1;
                continue;
            }
            for skip in ["script", "style", "noscript", "svg", "head"] {
                let open = format!("<{skip}");
                // The whole name: `<header>` holds the page's title and is not `<head>`.
                let whole = |at: usize| !bytes.get(at).is_some_and(|b| b.is_ascii_alphanumeric());
                if lower[i..].starts_with(&open) && whole(i + open.len()) {
                    let close = format!("</{skip}");
                    let end = lower[i..]
                        .match_indices(&close)
                        .find(|(e, _)| whole(i + e + close.len()));
                    if let Some((end, _)) = end {
                        i += end;
                    }
                    break;
                }
            }
            let tag_end = match tag_close(html, i) {
                Some(e) => e,
                None => break,
            };
            let tag = &lower[i..tag_end];
            let name: String = tag[1..]
                .trim_start_matches('/')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            let block = matches!(
                name.as_str(),
                "br" | "p"
                    | "div"
                    | "li"
                    | "ul"
                    | "ol"
                    | "tr"
                    | "table"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "section"
                    | "article"
                    | "header"
                    | "footer"
                    | "main"
                    | "nav"
                    | "aside"
                    | "blockquote"
                    | "pre"
                    | "hr"
                    | "dt"
                    | "dd"
                    | "option"
                    | "figcaption"
                    | "form"
            );
            if block {
                out.push('\n');
            } else if matches!(name.as_str(), "td" | "th") && !tag.starts_with("</") {
                // Without this the cells of a row run together into one word.
                out.push_str(" | ");
            } else if matches!(name.as_str(), "button" | "label" | "input" | "img" | "a") {
                // Side by side on the page is not the same word.
                out.push(' ');
            }
            i = tag_end;
        } else {
            let next = html[i..].find('<').map(|n| i + n).unwrap_or(html.len());
            out.push_str(&decode_entities(&html[i..next]));
            i = next;
        }
    }
    out.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The page asks whether a person is there instead of showing its content. Such a page is short;
/// a long article that mentions one of these words is an article.
pub fn bot_wall(text: &str) -> Option<&'static str> {
    if text.chars().count() > 2_500 {
        return None;
    }
    let t = text.to_lowercase();
    [
        "verify you are human",
        "verify that you are human",
        "verifying you are human",
        "are you a robot",
        "not a robot",
        "unusual traffic",
        "checking your browser",
        "checking if the site connection is secure",
        "enable javascript and cookies to continue",
        "complete the security check",
        "enter the characters you see below",
        "pardon our interruption",
        "request unsuccessful. incapsula",
        "press & hold to confirm",
    ]
    .into_iter()
    .find(|w| t.contains(w))
}

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let semi = rest
            .char_indices()
            .take(12)
            .find(|(_, c)| *c == ';')
            .map(|(i, _)| i);
        let Some(semi) = semi else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" | "ensp" | "emsp" | "thinsp" => Some(' '),
            "mdash" => Some('\u{2014}'),
            "ndash" => Some('\u{2013}'),
            "hellip" => Some('\u{2026}'),
            "lsquo" => Some('\u{2018}'),
            "rsquo" => Some('\u{2019}'),
            "ldquo" => Some('\u{201C}'),
            "rdquo" => Some('\u{201D}'),
            "bull" => Some('\u{2022}'),
            "middot" => Some('\u{B7}'),
            "euro" => Some('\u{20AC}'),
            "pound" => Some('\u{A3}'),
            "yen" => Some('\u{A5}'),
            "cent" => Some('\u{A2}'),
            "copy" => Some('\u{A9}'),
            "reg" => Some('\u{AE}'),
            "trade" => Some('\u{2122}'),
            "deg" => Some('\u{B0}'),
            "times" => Some('\u{D7}'),
            "laquo" => Some('\u{AB}'),
            "raquo" => Some('\u{BB}'),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Accept only http(s) URLs without embedded credentials. Loopback and private
/// addresses are refused unless GHOST_ALLOW_LOCAL_URLS=1 (used by tests).
pub fn validate_http_url(raw: &str) -> Result<Url> {
    validate_http_url_with(
        raw,
        std::env::var("GHOST_ALLOW_LOCAL_URLS").as_deref() == Ok("1"),
    )
}

pub fn validate_http_url_with(raw: &str, allow_local: bool) -> Result<Url> {
    let url = Url::parse(raw.trim()).map_err(|e| anyhow::anyhow!("invalid URL {raw:?}: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("only http and https URLs are allowed");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("URLs with embedded credentials are not allowed");
    }
    let Some(host) = url.host_str() else {
        bail!("URL has no host")
    };
    if !allow_local && is_local_host(host) {
        bail!("local and private network addresses are not allowed");
    }
    Ok(url)
}

fn is_local_host(host: &str) -> bool {
    let h = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") {
        return true;
    }
    match h.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
        }
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Err(_) => false,
    }
}

pub fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_is_utf8_safe() {
        let hindi = "नमस्ते दुनिया";
        let t = truncate_chars(hindi, 3);
        assert!(t.starts_with("नमस"));
        assert!(t.contains("truncated"));
        assert_eq!(truncate_chars("abc", 10), "abc");
        assert_eq!(preview("a  b\n c", 10), "a b c");
    }

    #[test]
    fn html_to_text_drops_scripts_and_decodes() {
        let html = "<html><head><title>x</title></head><body><script>var a=1;</script>\
                    <p>Price: &pound;5 &amp; &#8377;10</p><div>Second&nbsp;line</div></body></html>";
        let text = html_to_text(html);
        assert!(!text.contains("var a"));
        assert!(text.contains("₹10"));
        assert!(text.contains("& "));
        assert!(text.contains("Second line"));
    }

    #[test]
    fn html_to_text_keeps_what_a_reader_sees() {
        let html = "<html><head><title>x</title></head><body><header><h1>Bounty rules</h1></header><!-- <p>old > rule</p> -->\
                    <table><tr><th>Severity</th><th>Reward</th></tr><tr><td>Critical</td><td>&euro;5000</td></tr></table>\
                    <p>Only if score 5 < 10 &mdash; see <a href='/a'>terms</a><a href='/b'>FAQ</a></p><svg><text>icon</text></svg></body></html>";
        let text = html_to_text(html);
        assert!(text.starts_with("Bounty rules"), "{text}");
        assert!(
            text.contains("| Severity | Reward") && text.contains("| Critical | \u{20AC}5000"),
            "{text}"
        );
        assert!(
            text.contains("score 5 < 10 \u{2014} see terms FAQ"),
            "{text}"
        );
        assert!(
            !text.contains("rule</p>") && !text.contains("old") && !text.contains("icon"),
            "{text}"
        );
    }

    #[test]
    fn a_quoted_attribute_may_hold_a_closing_bracket() {
        // Wikipedia keeps template JSON, `>` included, in `data-mw`.
        let html = "<table data-mw='{\"parts\":[{\"wt\":\"a > b\"}]}' class=infobox><tr><td title=\"x>y\">Agra</td></tr></table>\
                    <img alt=\"1 > 0\" src=x.png><p>Built 1631<a href=/b>next</a></p>";
        let text = html_to_text(html);
        assert!(
            text.contains("Agra") && text.contains("Built 1631 next"),
            "{text}"
        );
        assert!(
            !text.contains("parts") && !text.contains("y\"") && !text.contains("0\""),
            "{text}"
        );
    }

    #[test]
    fn the_content_of_a_page_is_found() {
        let page = "<html><nav>Menu</nav><MAIN id=x><h1>Title</h1><nav class='in'>On this page <nav>deep</nav></nav><p>The text.</p>\
            <main-menu>kept</main-menu><footer>small print</footer> End</main><footer>Site footer</footer></html>";
        assert_eq!(
            html_to_text(&main_html(page).unwrap()),
            "Title\nThe text.\nkept\nEnd"
        );
        let role =
            r#"<div class="a"><div data-x="1" role="main"><div>One</div> two</div> three</div>"#;
        assert_eq!(html_to_text(&main_html(role).unwrap()), "One\ntwo");
        assert_eq!(
            html_to_text(&main_html("<p>x</p><article>Only one</article>").unwrap()),
            "Only one"
        );
        // A list of articles, nothing marked, and a part that is never closed: the whole page is taken.
        for whole in [
            "<article>a</article><article>b</article>",
            "<p>plain</p>",
            "<main><p>open",
            "",
        ] {
            assert!(main_html(whole).is_none(), "{whole}");
        }
        assert_eq!(
            shared_words("Rust traits kya hain", "About a trait in rust"),
            1.0
        );
        assert_eq!(shared_words("kya hai", "anything"), 0.0);
    }

    #[test]
    fn heads_end_between_letters() {
        assert_eq!(head("नमस्ते", 4), "न");
        assert_eq!(head("abc", 10), "abc");
        assert_eq!(head("नमस्ते", 0), "");
    }

    #[test]
    fn words_meet_across_scripts() {
        assert_eq!(keywords("मेरा पसंदीदा एडिटर क्या है?"), vec!["पसंदीदा", "एडिटर"]);
        assert_eq!(
            keywords("mera favourite editor kya hai"),
            vec!["favourite", "editor"]
        );
        assert_eq!(
            keywords("What is the Wi-Fi password, please?"),
            vec!["wi", "fi", "password"]
        );
        for (a, b) in [
            ("एडिटर", "editor"),
            ("नोटपैड", "notepad"),
            ("पासवर्ड", "password"),
            ("मीटिंग", "meeting"),
            ("प्रोजेक्ट", "project"),
            ("बर्थडे", "birthday"),
            ("invoice", "invoices"),
            ("गूगल", "google"),
        ] {
            assert!(
                same_word(a, b) && same_word(b, a),
                "{a} {b} ({} {})",
                sound(a),
                sound(b)
            );
        }
        for (a, b) in [
            ("editor", "auditor"),
            ("cat", "cut"),
            ("note", "net"),
            ("निशा", "नाश्ता"),
            ("report", "repeat"),
            ("paris", "press"),
        ] {
            assert!(!same_word(a, b), "{a} {b} ({} {})", sound(a), sound(b));
        }
        let texts = [
            "Favourite editor is Helix",
            "The user likes tea",
            "Wi-Fi password is on the router",
        ];
        let r = relevance("मेरा फेवरेट एडिटर कौन सा है", &texts);
        assert!(r[0] > 0.5 && r[1] == 0.0 && r[2] == 0.0, "{r:?}");
        assert_eq!(relevance("kya hai", &texts), vec![0.0; 3]);
    }

    #[test]
    fn bot_checks_are_not_content() {
        assert!(bot_wall("Just a moment...\nEnable JavaScript and cookies to continue").is_some());
        assert!(bot_wall("Our systems have detected unusual traffic from your network").is_some());
        assert!(bot_wall("Bounty rules: critical 5000, high 2000").is_none());
        assert!(bot_wall(&format!(
            "How to tell whether you are a robot: are you a robot? {}",
            "Long article. ".repeat(300)
        ))
        .is_none());
    }

    #[test]
    fn url_validation() {
        let v = |u: &str| validate_http_url_with(u, false);
        assert!(v("https://example.com/a").is_ok());
        assert!(v("ftp://example.com").is_err());
        assert!(v("https://user:pw@example.com").is_err());
        assert!(v("http://127.0.0.1:8080").is_err());
        assert!(v("http://192.168.1.4/").is_err());
        assert!(v("http://localhost/").is_err());
        assert!(validate_http_url_with("http://127.0.0.1:8080", true).is_ok());
    }
}
