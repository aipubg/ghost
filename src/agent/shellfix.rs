//! Bash habits put into Windows PowerShell 5.1.
//!
//! Models write `ls -la && cat x | head -5 2>/dev/null` whatever they are told, and each
//! of those is an error in PowerShell 5.1. What has one clear meaning is rewritten before
//! it runs; anything else is left exactly as it was. Text inside quotes is never touched.
//!
//! Pure text work, so it can be tested alone.

/// One statement cut into words; quotes stay part of their word.
fn split_words(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut depth = 0i32;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match quote {
            Some(q) => {
                cur.push(c);
                if c == '`' && q == '"' {
                    cur.extend(it.next());
                } else if c == q {
                    quote = None;
                }
            }
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                cur.push(c);
            }
            None if c == '`' => {
                cur.push(c);
                cur.extend(it.next());
            }
            None if c.is_whitespace() && depth <= 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => {
                match c {
                    '(' | '{' | '[' => depth += 1,
                    ')' | '}' | ']' => depth -= 1,
                    _ => {}
                }
                cur.push(c);
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Split at top level (outside quotes, brackets and comments) on `&&`, `||`, `|`, `;` and
/// line breaks. Returns the pieces, each with the separator that came before it.
/// None when the text is not plain enough to take apart safely.
fn split_top(s: &str) -> Option<Vec<(String, String)>> {
    if s.contains("@'") || s.contains("@\"") || s.contains("<#") || s.contains("<<") {
        return None;
    }
    let c: Vec<char> = s.chars().collect();
    let mut out: Vec<(String, String)> = Vec::new();
    let (mut sep, mut cur) = (String::new(), String::new());
    let (mut depth, mut quote): (i32, Option<char>) = (0, None);
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if let Some(q) = quote {
            cur.push(ch);
            if ch == '`' && q == '"' && i + 1 < c.len() {
                cur.push(c[i + 1]);
                i += 1;
            } else if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                cur.push(ch);
            }
            '`' => {
                cur.push(ch);
                if i + 1 < c.len() {
                    cur.push(c[i + 1]);
                    i += 1;
                }
            }
            '#' if cur.trim().is_empty() || cur.ends_with(char::is_whitespace) => {
                // A comment runs to the end of the line.
                while i < c.len() && c[i] != '\n' {
                    cur.push(c[i]);
                    i += 1;
                }
                continue;
            }
            '(' | '{' | '[' => {
                depth += 1;
                cur.push(ch);
            }
            ')' | '}' | ']' => {
                depth -= 1;
                cur.push(ch);
            }
            _ if depth == 0 && matches!(ch, ';' | '\n' | '|' | '&') => {
                let double = c.get(i + 1) == Some(&ch) && matches!(ch, '&' | '|');
                // `&` alone is the call operator or part of a redirection (`2>&1`, `&>`).
                if ch == '&' && !double {
                    cur.push(ch);
                    i += 1;
                    continue;
                }
                out.push((std::mem::take(&mut sep), std::mem::take(&mut cur)));
                sep = if double {
                    format!("{ch}{ch}")
                } else {
                    ch.to_string()
                };
                i += if double { 2 } else { 1 };
                continue;
            }
            _ => cur.push(ch),
        }
        i += 1;
    }
    if quote.is_some() || depth != 0 {
        return None;
    }
    out.push((sep, cur));
    Some(out)
}

/// `-la`, `-lh`, `-1`: flags only Unix `ls` has. `-Recurse` is PowerShell and stays.
fn unix_flags(w: &str, allowed: &str) -> bool {
    w.len() > 1 && w.starts_with('-') && w[1..].chars().all(|c| allowed.contains(c))
}

fn plain(w: &str) -> bool {
    !w.is_empty()
        && !w.starts_with('-')
        && !w.starts_with(['>', '<', '|', '&'])
        && !w.starts_with("2>")
        && !w.starts_with("*>")
}

/// `-5`, `-n 5`, `-n5`, or nothing (10).
fn line_count(words: &[String]) -> Option<u32> {
    match words {
        [] => Some(10),
        [one] => one
            .strip_prefix("-n")
            .or(one.strip_prefix('-'))
            .and_then(|n| n.parse().ok()),
        [flag, n] if flag == "-n" => n.parse().ok(),
        _ => None,
    }
}

/// A single-quoted PowerShell string.
fn quoted(w: &str) -> String {
    if w.starts_with(['\'', '"', '$', '(']) {
        w.to_owned()
    } else {
        format!("'{}'", w.replace('\'', "''"))
    }
}

/// The redirections at the end of a command, in PowerShell's words.
fn redirections(w: &str) -> Option<&'static str> {
    Some(match w {
        "2>/dev/null" => "2>$null",
        ">/dev/null" | "1>/dev/null" => ">$null",
        "&>/dev/null" | ">&/dev/null" => "*>$null",
        _ => return None,
    })
}

/// One command of a pipeline. `after_pipe` is true when something is piped into it.
fn fix_command(cmd: &str, after_pipe: bool) -> Option<String> {
    let lead: String = cmd.chars().take_while(|c| c.is_whitespace()).collect();
    let words = split_words(cmd);
    let mut changed = false;
    // Redirections first: `2> /dev/null` may be two words.
    let mut w: Vec<String> = Vec::new();
    let mut k = 0;
    while k < words.len() {
        let joined = match words.get(k + 1) {
            Some(n)
                if n == "/dev/null" && matches!(words[k].as_str(), ">" | "2>" | "1>" | "&>") =>
            {
                Some(format!("{}{n}", words[k]))
            }
            _ => None,
        };
        match redirections(joined.as_deref().unwrap_or(&words[k])) {
            Some(r) => {
                w.push(r.to_owned());
                changed = true;
            }
            None => w.push(words[k].clone()),
        }
        k += if joined.is_some() { 2 } else { 1 };
    }
    // `>$null 2>&1` sends both away; PowerShell writes that `*>$null`.
    if let Some(p) = w
        .windows(2)
        .position(|p| p[0] == ">$null" && p[1] == "2>&1")
    {
        w.splice(p..p + 2, ["*>$null".to_owned()]);
    }
    for x in w.iter_mut() {
        if x.contains("/mnt/c/") && !x.starts_with('\'') {
            *x = x.replace("/mnt/c/", "C:/");
            changed = true;
        }
    }
    let Some(name) = w.first().cloned() else {
        return None;
    };
    let args = w[1..].to_vec();
    let tail_at = args
        .iter()
        .position(|a| !plain(a) && !a.starts_with('-'))
        .unwrap_or(args.len());
    let (own, tail) = args.split_at(tail_at);
    let (flags, rest): (Vec<String>, Vec<String>) =
        own.iter().cloned().partition(|a| a.starts_with('-'));
    let line = |s: String| -> String {
        if tail.is_empty() {
            s
        } else {
            format!("{s} {}", tail.join(" "))
        }
    };
    let new = match name.as_str() {
        "ls" | "dir" | "ll"
            if !flags.is_empty() && flags.iter().all(|f| unix_flags(f, "alhrtRFA1S")) =>
        {
            let recurse = flags.iter().any(|f| f.contains('R'));
            let mut s = String::from("Get-ChildItem -Force");
            if recurse {
                s.push_str(" -Recurse");
            }
            if !rest.is_empty() {
                s.push_str(&format!(" {}", rest.join(", ")));
            }
            Some(line(s))
        }
        "ll" if flags.is_empty() => Some(line(
            format!("Get-ChildItem -Force {}", rest.join(", "))
                .trim_end()
                .to_owned(),
        )),
        "mkdir" if flags.iter().any(|f| f == "-p") && flags.len() == 1 && !rest.is_empty() => {
            Some(line(format!(
                "New-Item -ItemType Directory -Force {} | Out-Null",
                rest.join(", ")
            )))
        }
        "touch" if flags.is_empty() && !rest.is_empty() => Some(line(
            rest.iter()
                .map(|f| {
                    format!(
                        "if (-not (Test-Path {f})) {{ New-Item -ItemType File {f} | Out-Null }}"
                    )
                })
                .collect::<Vec<_>>()
                .join("; "),
        )),
        "which" if flags.is_empty() && !rest.is_empty() => Some(line(format!(
            "(Get-Command {} -ErrorAction SilentlyContinue).Source",
            rest.join(", ")
        ))),
        "cp" if flags
            .iter()
            .any(|f| matches!(f.as_str(), "-r" | "-R" | "-rf" | "-a"))
            && flags.len() == 1
            && rest.len() == 2 =>
        {
            Some(line(format!(
                "Copy-Item -Recurse -Force {} {}",
                rest[0], rest[1]
            )))
        }
        "export" if rest.len() == 1 && rest[0].contains('=') => {
            let (k, v) = rest[0].split_once('=').unwrap_or_default();
            Some(line(format!(
                "$env:{k} = {}",
                if v.is_empty() { "''".into() } else { quoted(v) }
            )))
        }
        "python3" | "python3.11" | "python3.12" | "python3.13" => {
            Some(format!("python {}", args.join(" ")))
        }
        "pip3" => Some(format!("pip {}", args.join(" "))),
        // PowerShell's own `curl` is Invoke-WebRequest and knows none of these. A bare
        // `curl <url>` means "print the body" too, which Invoke-WebRequest does not do.
        "curl"
            if (flags.is_empty() && rest.iter().any(|r| r.contains("://")))
                || flags.iter().any(|f| {
                    !matches!(
                        f.as_str(),
                        "-Uri"
                            | "-Method"
                            | "-Headers"
                            | "-Body"
                            | "-OutFile"
                            | "-UseBasicParsing"
                            | "-TimeoutSec"
                    )
                }) =>
        {
            Some(format!("curl.exe {}", args.join(" ")))
        }
        "wget"
            if flags
                .iter()
                .any(|f| matches!(f.as_str(), "-q" | "-O" | "-qO-" | "--quiet")) =>
        {
            let urls: Vec<&String> = rest.iter().filter(|r| r.contains("://")).collect();
            match urls.as_slice() {
                [u] if flags.iter().any(|f| f == "-qO-") => Some(line(format!(
                    "(Invoke-WebRequest -UseBasicParsing {u}).Content"
                ))),
                [u] => {
                    let out = rest.iter().find(|r| !r.contains("://"));
                    out.map(|o| {
                        line(format!(
                            "Invoke-WebRequest -UseBasicParsing {u} -OutFile {o}"
                        ))
                    })
                }
                _ => None,
            }
        }
        "echo" if flags.len() == 1 && matches!(flags[0].as_str(), "-e" | "-n" | "-ne") => {
            Some(line(format!("Write-Output {}", rest.join(" "))))
        }
        "unzip" => match (flags.iter().position(|f| f == "-d"), rest.as_slice()) {
            (Some(_), [zip, dir]) => Some(line(format!(
                "Expand-Archive -Force -Path {zip} -DestinationPath {dir}"
            ))),
            (None, [zip]) => Some(line(format!(
                "Expand-Archive -Force -Path {zip} -DestinationPath ."
            ))),
            _ => None,
        },
        "head" | "tail" => {
            let which = if name == "head" { "First" } else { "Last" };
            let (files, counts): (Vec<String>, Vec<String>) = own
                .iter()
                .cloned()
                .partition(|a| plain(a) && a.parse::<u32>().is_err());
            match (line_count(&counts), files.as_slice()) {
                (Some(n), []) if after_pipe => Some(line(format!("Select-Object -{which} {n}"))),
                (Some(n), [f]) if !after_pipe => {
                    let how = if name == "head" { "TotalCount" } else { "Tail" };
                    Some(line(format!("Get-Content {f} -{how} {n}")))
                }
                _ => None,
            }
        }
        "wc" if after_pipe && flags == ["-l"] && rest.is_empty() => Some(line(
            "Measure-Object -Line | Select-Object -ExpandProperty Lines".into(),
        )),
        "uniq" if after_pipe && own.is_empty() => Some(line("Select-Object -Unique".into())),
        "grep" | "egrep" => {
            let letters: String = flags
                .iter()
                .filter(|f| !f.starts_with("--"))
                .map(|f| f[1..].to_owned())
                .collect();
            let known = letters.chars().all(|c| "ivErRnEhHwo".contains(c))
                && !flags.iter().any(|f| f.starts_with("--"));
            let (true, Some(pattern)) = (
                known && !letters.contains(['w', 'o', 'H', 'h']),
                rest.first(),
            ) else {
                return changed.then(|| format!("{lead}{}", w.join(" ")));
            };
            let mut how = format!("Select-String -Pattern {}", quoted(pattern));
            if letters.contains('v') {
                how.push_str(" -NotMatch");
            }
            if !letters.contains('i') {
                how.push_str(" -CaseSensitive");
            }
            let files = &rest[1..];
            if after_pipe && files.is_empty() {
                Some(line(format!("Out-String -Stream | {how}")))
            } else if !after_pipe && letters.contains(['r', 'R']) {
                let dir = files.first().map_or(".", String::as_str);
                Some(line(format!("Get-ChildItem -Recurse -File {dir} | {how}")))
            } else if !after_pipe && !files.is_empty() {
                Some(line(format!("{how} -Path {}", files.join(", "))))
            } else {
                None
            }
        }
        _ => None,
    };
    match new {
        Some(n) => Some(format!("{lead}{n}")),
        None => changed.then(|| format!("{lead}{}", w.join(" "))),
    }
}

/// The same command in PowerShell 5.1, when it was written in bash; None when there is
/// nothing to change or it is not plain enough to change safely.
pub fn fix(command: &str) -> Option<String> {
    let pieces = split_top(command)?;
    let mut changed = false;
    let fixed: Vec<(String, String)> = pieces
        .iter()
        .map(|(sep, piece)| match fix_command(piece, sep == "|") {
            Some(f) => {
                changed = true;
                (sep.clone(), f)
            }
            None => (sep.clone(), piece.clone()),
        })
        .collect();

    // Statements (separated by `;` or a line break), each a chain of pipelines.
    let mut out = String::new();
    let mut i = 0;
    while i < fixed.len() {
        let mut j = i + 1;
        while j < fixed.len() && !matches!(fixed[j].0.as_str(), ";" | "\n") {
            j += 1;
        }
        if i > 0 {
            out.push_str(&fixed[i].0);
        }
        let mut links: Vec<(&str, String)> = vec![("", fixed[i].1.clone())];
        for (sep, piece) in &fixed[i + 1..j] {
            match (sep.as_str(), links.last_mut()) {
                ("|", Some(last)) => {
                    last.1 = format!("{} | {}", last.1.trim_end(), piece.trim_start())
                }
                (op, _) => links.push((op, piece.clone())),
            }
        }
        let ops: Vec<&str> = links[1..].iter().map(|l| l.0).collect();
        if ops.is_empty() {
            out.push_str(&links[0].1);
        } else if ops.iter().all(|o| *o == "&&") {
            let mut tail = String::new();
            for (n, (_, cmd)) in links.iter().enumerate().rev() {
                let cmd = cmd.trim();
                if cmd.is_empty() {
                    return None;
                }
                tail = match (n, tail.is_empty()) {
                    (0, _) => format!("{cmd}; if ($?) {{ {tail} }}"),
                    (_, true) => cmd.to_owned(),
                    _ => format!("{cmd}; if ($?) {{ {tail} }}"),
                };
            }
            out.push_str(&tail);
            changed = true;
        } else if ops == ["||"] && !links[0].1.trim().is_empty() && !links[1].1.trim().is_empty() {
            let other = match links[1].1.trim() {
                "true" | ":" => "$null = 1".to_owned(),
                c => c.to_owned(),
            };
            out.push_str(&format!(
                "{}; if (-not $?) {{ {other} }}",
                links[0].1.trim()
            ));
            changed = true;
        } else {
            // A mixture whose meaning depends on both: left to the model.
            return None;
        }
        i = j;
    }
    (changed && out.trim() != command.trim()).then_some(out)
}

/// `python -c "…"` whose code has quotes of its own: PowerShell 5.1 drops those quotes on
/// the way to python. Returns the text before, the code, and the text after.
pub fn inline_python(command: &str) -> Option<(String, String, String)> {
    let at = ["python -c ", "python3 -c ", "py -c "]
        .iter()
        .find_map(|k| {
            let p = command.find(k)?;
            let free = p == 0 || command[..p].ends_with([' ', ';', '\n', '(', '{', '|', '=']);
            free.then_some((p, p + k.len()))
        })?;
    let rest = &command[at.1..];
    let lead = rest.len() - rest.trim_start().len();
    let rest = rest.trim_start();
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let mut code = String::new();
    let mut end = None;
    let mut it = rest.char_indices().skip(1).peekable();
    while let Some((i, c)) = it.next() {
        match c {
            '\\' if quote == '"' && it.peek().is_some_and(|(_, n)| *n == '"') => {
                code.push('"');
                it.next();
            }
            '`' if quote == '"' && it.peek().is_some_and(|(_, n)| matches!(n, '"' | '$' | '`')) => {
                code.extend(it.next().map(|(_, n)| n));
            }
            c if c == quote && it.peek().is_some_and(|(_, n)| *n == quote) => {
                code.push(c);
                it.next();
            }
            c if c == quote => {
                end = Some(i + 1);
                break;
            }
            c => code.push(c),
        }
    }
    let end = end?;
    // A `$name` in double quotes is PowerShell's to fill in, so it is left alone.
    let expands = quote == '"' && code.contains('$');
    (code.contains('"') && !expands && !code.trim().is_empty()).then(|| {
        (
            command[..at.0].to_owned(),
            code,
            command[at.1 + lead + end..].to_owned(),
        )
    })
}

/// Bash that has no one-to-one meaning here: say so instead of letting PowerShell fail on it.
pub fn untranslatable(command: &str) -> Option<&'static str> {
    let c = command.trim_start();
    let has = |k: &str| c.contains(k);
    if has("<<'EOF'") || has("<<EOF") || has("<< EOF") || has("<< 'EOF'") || has("<<\"EOF\"") {
        return Some("That is a bash here-document. Use write_file for the content, or a PowerShell here-string: @'…'@ with the closing '@ alone on its line.");
    }
    let looped =
        (c.starts_with("for ") || has("; for ") || has("\nfor ")) && has("; do") && has("done");
    if looped {
        return Some("That is a bash loop. In PowerShell: foreach ($x in 'a','b') { … $x … }");
    }
    if (c.starts_with("if [") || has("; if [") || has("\nif [")) && has("then") {
        return Some("That is a bash test. In PowerShell: if (Test-Path 'C:\\x') { … } else { … }");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(s: &str) -> String {
        fix(s).unwrap_or_else(|| "(unchanged)".into())
    }

    #[test]
    fn bash_from_real_runs_becomes_powershell() {
        assert_eq!(
            f("cd E:\\x && ls -la"),
            "cd E:\\x; if ($?) { Get-ChildItem -Force }"
        );
        assert_eq!(f("a && b && c"), "a; if ($?) { b; if ($?) { c } }");
        assert_eq!(
            f("ls -R 'E:\\ghost\\skills' 2>&1 | head -60"),
            "Get-ChildItem -Force -Recurse 'E:\\ghost\\skills' 2>&1 | Select-Object -First 60"
        );
        assert_eq!(
            f("pip list 2>/dev/null | grep -i google"),
            "pip list 2>$null | Out-String -Stream | Select-String -Pattern 'google'"
        );
        assert_eq!(
            f("cat x.txt | tail -n 5"),
            "cat x.txt | Select-Object -Last 5"
        );
        assert_eq!(
            f("mkdir -p 'C:\\a b\\c' && echo ready"),
            "New-Item -ItemType Directory -Force 'C:\\a b\\c' | Out-Null; if ($?) { echo ready }"
        );
        assert_eq!(f("python3 x.py"), "python x.py");
        assert_eq!(
            f("curl -sL --max-time 30 \"https://a.b/c\" -H \"User-Agent: x\""),
            "curl.exe -sL --max-time 30 \"https://a.b/c\" -H \"User-Agent: x\""
        );
        assert_eq!(
            f("curl \"https://export.arxiv.org/api/query?id_list=2402.03300\""),
            "curl.exe \"https://export.arxiv.org/api/query?id_list=2402.03300\""
        );
        assert_eq!(
            f("which nmap"),
            "(Get-Command nmap -ErrorAction SilentlyContinue).Source"
        );
        assert_eq!(f("export A=b"), "$env:A = 'b'");
        assert_eq!(f("head -20 a.txt"), "Get-Content a.txt -TotalCount 20");
        assert_eq!(f("test.exe > /dev/null 2>&1"), "test.exe *>$null");
        assert_eq!(f("foo || true"), "foo; if (-not $?) { $null = 1 }");
        assert_eq!(
            f("ls -la; echo '---'; ls -la .."),
            "Get-ChildItem -Force; echo '---'; Get-ChildItem -Force .."
        );
        assert_eq!(
            f("grep -rn TODO src"),
            "Get-ChildItem -Recurse -File src | Select-String -Pattern 'TODO' -CaseSensitive"
        );
    }

    #[test]
    fn powershell_is_left_alone() {
        for s in [
            "Get-ChildItem -Recurse | Where-Object { $_.Name -match 'a && b' }",
            "ls -Recurse",
            "$x = @'\na && b\n'@; $x",
            "Write-Output \"a && b | head -5\"",
            "Get-Process | Sort-Object WS -Descending | Select-Object -First 5",
            "if ($a) { b } else { c }",
            "curl -Uri https://x -Method Get",
            "& 'C:\\Program Files\\x\\y.exe' a b",
            "Get-Content a.txt 2>&1 | Out-String",
            "a && b || c",
            "# comment with && and | head\nGet-Date",
            "foreach ($x in 1..3) { ls -la }",
            "echo 'it''s && fine'",
        ] {
            assert_eq!(fix(s), None, "{s}");
        }
    }

    #[test]
    fn python_code_with_quotes_is_taken_out() {
        let (a, code, b) =
            inline_python("$x=1; python -c \"import os; print(\\\"hi\\\")\" 2>&1").unwrap();
        assert_eq!(
            (a.as_str(), code.as_str(), b.as_str()),
            ("$x=1; ", "import os; print(\"hi\")", " 2>&1")
        );
        let (_, code, _) = inline_python("python3 -c 'print(r\"C:\\Users\")'").unwrap();
        assert_eq!(code, "print(r\"C:\\Users\")");
        assert!(inline_python("python -c \"print(1)\"").is_none());
        assert!(inline_python("python -c \"print('$name', \\\"x\\\")\"").is_none());
        assert!(inline_python("mypython -c \"print(\\\"x\\\")\"").is_none());
        assert!(inline_python("python x.py -c \"a\"").is_none());
    }

    #[test]
    fn what_cannot_be_translated_is_named() {
        assert!(untranslatable("for d in a b; do echo $d; done")
            .unwrap()
            .contains("foreach"));
        assert!(untranslatable("cat > x <<'EOF'\nhi\nEOF")
            .unwrap()
            .contains("here-"));
        assert!(untranslatable("foreach ($x in 1..3) { $x }").is_none());
        assert!(untranslatable("Get-Date").is_none());
    }
}
