//! PDF form filling: inspect → fill a copy → verify.
//!
//! 1. `pdf_form_fields` lists the form's fields (name, type, current value,
//!    allowed choices) so values are matched to real field names, not guessed.
//! 2. `fill_pdf_form` writes the values into a NEW file (the original is never
//!    changed). Unknown field names and invalid choices are refused before
//!    anything is written.
//! 3. The new file is read back and every value compared; the result says
//!    exactly which fields hold what, and which (if any) did not take.
//!
//! Uses Python with the `pypdf` package (`pip install pypdf`).

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const SCRIPT: &str = r#"
import sys, json
try:
    from pypdf import PdfReader, PdfWriter
    from pypdf.generic import NameObject
except ImportError:
    print(json.dumps({"error": "The Python package pypdf is missing. Install it with: pip install pypdf"})); sys.exit(0)

def fields_of(path):
    r = PdfReader(path)
    if r.is_encrypted:
        try: r.decrypt("")
        except Exception: pass
    out = []
    for name, f in (r.get_fields() or {}).items():
        ft = str(f.get("/FT", ""))
        kind = {"/Tx": "text", "/Btn": "checkbox", "/Ch": "choice", "/Sig": "signature"}.get(ft, ft or "unknown")
        states = []
        if "/_States_" in f: states = [str(s) for s in f["/_States_"]]
        opts = []
        for o in f.get("/Opt", []) or []:
            opts.append(str(o[1] if isinstance(o, list) and len(o) > 1 else o))
        v = f.get("/V")
        out.append({"name": name, "type": kind, "value": "" if v is None else str(v),
                    "states": states, "options": opts, "readonly": bool(int(f.get("/Ff", 0)) & 1)})
    return {"pages": len(r.pages), "fields": out}

data = json.load(sys.stdin)
if data["op"] == "fields":
    print(json.dumps(fields_of(data["path"]))); sys.exit(0)

r = PdfReader(data["path"])
w = PdfWriter(clone_from=r)
values = data["values"]
for page in w.pages:
    w.update_page_form_field_values(page, values, auto_regenerate=False)
w.set_need_appearances_writer(True)
with open(data["output"], "wb") as fh:
    w.write(fh)
print(json.dumps(fields_of(data["output"])))
"#;

async fn python(input: &Value) -> Result<Value> {
    use tokio::io::AsyncWriteExt;
    let py = tokio::task::spawn_blocking(crate::python_bridge::find_python)
        .await?
        .context("Python 3 was not found; install Python (and then: pip install pypdf), or set GHOST_PYTHON")?;
    let mut cmd = tokio::process::Command::new(py);
    cmd.args(["-I", "-X", "utf8", "-c", SCRIPT])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().context("python stdin unavailable")?;
    stdin
        .write_all(serde_json::to_string(input)?.as_bytes())
        .await?;
    drop(stdin);
    let out = tokio::time::timeout(std::time::Duration::from_secs(90), child.wait_with_output())
        .await
        .context("reading the PDF took too long and was stopped")??;
    if !out.status.success() {
        bail!(
            "the PDF could not be read: {}",
            super::text::preview(&String::from_utf8_lossy(&out.stderr), 600)
        );
    }
    let v: Value =
        serde_json::from_slice(&out.stdout).context("unexpected output from the PDF helper")?;
    if let Some(e) = v["error"].as_str() {
        bail!("{e}");
    }
    Ok(v)
}

fn pdf_path(p: &str) -> Result<PathBuf> {
    let path = PathBuf::from(p.trim());
    if !path.is_absolute() {
        bail!("give the full path of the PDF");
    }
    if !path.is_file() {
        bail!("{} does not exist", path.display());
    }
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    {
        bail!("{} is not a .pdf file", path.display());
    }
    Ok(path)
}

/// Step 1: the form's fields as the model should see them.
pub async fn fields(path: &str) -> Result<String> {
    let path = pdf_path(path)?;
    let v = python(&json!({ "op": "fields", "path": path })).await?;
    let list = v["fields"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        return Ok(format!(
            "{} has {} page(s) and no fillable form fields. It may be a scanned or flat PDF; it can't be filled field by field.",
            path.display(),
            v["pages"]
        ));
    }
    let mut s = format!("{} — {} fillable field(s):\n", path.display(), list.len());
    for f in &list {
        s.push_str(&format!(
            "- {:?} [{}]",
            f["name"].as_str().unwrap_or(""),
            f["type"].as_str().unwrap_or("")
        ));
        if f["readonly"] == true {
            s.push_str(" read-only");
        }
        let value = f["value"].as_str().unwrap_or("");
        if !value.is_empty() {
            s.push_str(&format!(" = {value:?}"));
        }
        for key in ["options", "states"] {
            let opts: Vec<&str> = f[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o.as_str())
                .collect();
            if !opts.is_empty() {
                s.push_str(&format!(" choices: {}", opts.join(" | ")));
            }
        }
        s.push('\n');
    }
    s.push_str("\nFill it with fill_pdf_form using these exact names; it writes a new file and checks every value.");
    Ok(s)
}

/// Default output: "<name> (filled).pdf" next to the original, never overwriting a file.
fn output_for(src: &Path, requested: Option<&str>) -> Result<PathBuf> {
    let out = match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => {
            let stem = src
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "form".into());
            let mut n = 1;
            loop {
                let name = if n == 1 {
                    format!("{stem} (filled).pdf")
                } else {
                    format!("{stem} (filled {n}).pdf")
                };
                let cand = src.with_file_name(name);
                if !cand.exists() {
                    break cand;
                }
                n += 1;
            }
        }
    };
    if !out.is_absolute() {
        bail!("`output` must be a full path");
    }
    if out == src {
        bail!("the original is never overwritten; choose a different output file");
    }
    if out.exists() {
        bail!("{} already exists; choose another name", out.display());
    }
    Ok(out)
}

/// Steps 2 and 3: fill a copy, then read it back and compare.
pub async fn fill(path: &str, values: &Value, output: Option<&str>) -> Result<String> {
    let src = pdf_path(path)?;
    let wanted = values
        .as_object()
        .filter(|o| !o.is_empty())
        .context("`values` maps field names to the text to put in them")?;
    let before = python(&json!({ "op": "fields", "path": src })).await?;
    let known: Vec<Value> = before["fields"].as_array().cloned().unwrap_or_default();
    if known.is_empty() {
        bail!("this PDF has no fillable form fields");
    }
    // Check everything before writing anything.
    let mut clean = serde_json::Map::new();
    for (name, v) in wanted {
        let Some(f) = known
            .iter()
            .find(|f| f["name"].as_str() == Some(name.as_str()))
        else {
            let names: Vec<&str> = known
                .iter()
                .filter_map(|f| f["name"].as_str())
                .take(40)
                .collect();
            bail!(
                "there is no field named {name:?}. Fields: {}",
                names.join(", ")
            );
        };
        if f["readonly"] == true {
            bail!("field {name:?} is read-only");
        }
        if f["type"] == "signature" {
            bail!("field {name:?} is a signature field; the user signs it themselves");
        }
        let text = match v {
            Value::String(s) => s.clone(),
            Value::Bool(b) => {
                if *b {
                    "/Yes".into()
                } else {
                    "/Off".into()
                }
            }
            other => other.to_string(),
        };
        let choices: Vec<String> = ["options", "states"]
            .iter()
            .flat_map(|k| f[*k].as_array().cloned().unwrap_or_default())
            .filter_map(|o| o.as_str().map(str::to_owned))
            .collect();
        let text = if f["type"] == "checkbox" && !choices.is_empty() {
            // A checkbox takes one of its own states ("/Yes", "/On", "/1"…); "/Off" clears it.
            let on = choices
                .iter()
                .find(|s| s.as_str() != "/Off")
                .cloned()
                .unwrap_or_else(|| "/Yes".into());
            match text.trim().to_lowercase().as_str() {
                "/off" | "off" | "false" | "no" | "" => "/Off".to_owned(),
                _ if choices.contains(&text) => text,
                _ => on,
            }
        } else {
            if f["type"] == "choice" && !choices.is_empty() && !choices.contains(&text) {
                bail!(
                    "{text:?} is not a choice for {name:?}; choices: {}",
                    choices.join(" | ")
                );
            }
            text
        };
        clean.insert(name.clone(), Value::String(text));
    }
    let out = output_for(&src, output)?;
    let after = python(&json!({ "op": "fill", "path": src, "output": out, "values": Value::Object(clean.clone()) })).await?;
    // Read back: does each field now hold what was asked?
    let mut ok = Vec::new();
    let mut wrong = Vec::new();
    for (name, want) in &clean {
        let got = after["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|f| f["name"].as_str() == Some(name.as_str()))
            .and_then(|f| f["value"].as_str())
            .unwrap_or("")
            .to_owned();
        let want = want.as_str().unwrap_or("");
        if got == want || got.trim_start_matches('/') == want.trim_start_matches('/') {
            ok.push(format!("{name} = {got:?}"));
        } else {
            wrong.push(format!("{name}: wanted {want:?}, the file has {got:?}"));
        }
    }
    let mut s = format!("Wrote {} (the original was not changed).\nChecked by reading it back — {} of {} field(s) hold the right value:\n", out.display(), ok.len(), clean.len());
    for line in &ok {
        s.push_str(&format!("✓ {line}\n"));
    }
    for line in &wrong {
        s.push_str(&format!("✗ {line}\n"));
    }
    if !wrong.is_empty() {
        s.push_str("Some values did not take; tell the user which ones instead of saying the form is complete.\n");
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("ghost-pdf-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("tax.pdf");
        std::fs::write(&src, b"%PDF-1.4").unwrap();
        let first = output_for(&src, None).unwrap();
        assert!(first.ends_with("tax (filled).pdf"));
        std::fs::write(&first, b"x").unwrap();
        assert!(output_for(&src, None)
            .unwrap()
            .ends_with("tax (filled 2).pdf"));
        assert!(output_for(&src, Some(src.to_str().unwrap())).is_err());
        assert!(output_for(&src, Some(first.to_str().unwrap())).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
