//! Credential vault on Windows DPAPI, which binds the ciphertext to this Windows user, with
//! the label passed as DPAPI's optional entropy. Values never leave this module
//! in logs or tool output.
//!
//! vault.json is the only place they are kept in. A second copy in the Windows Credential
//! Locker was shared by every Ghost folder: made-up keys from the self-test came back as
//! keys of the real Ghost, and deleted ones lived on there.

use anyhow::{bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const LABEL: &[u8] = b"ghost:credential:v1";

#[derive(Default, Serialize, Deserialize)]
struct File {
    v: u32,
    entries: BTreeMap<String, String>,
}

fn path(dir: &Path) -> PathBuf {
    dir.join("vault.json")
}

fn check_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 40
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        bail!("credential names use a-z, 0-9, '-' and '_' (for example: anthropic, openai)");
    }
    Ok(())
}

fn load(dir: &Path) -> Result<File> {
    match std::fs::read_to_string(path(dir)) {
        Ok(t) => serde_json::from_str(&t).context("vault.json is damaged"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(File {
            v: 1,
            ..Default::default()
        }),
        Err(e) => Err(e.into()),
    }
}

fn store(dir: &Path, f: &File) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = path(dir).with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(f)?)?;
    std::fs::rename(tmp, path(dir))?;
    Ok(())
}

pub fn set(dir: &Path, name: &str, secret: &str) -> Result<()> {
    check_name(name)?;
    // Pasted text can carry a byte-order mark or zero-width characters that trim() keeps.
    let secret = secret.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '\u{feff}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}'
            )
    });
    if secret.is_empty() {
        bail!("the secret is empty");
    }
    let sealed = dpapi::protect(secret.as_bytes(), LABEL)?;
    let mut f = load(dir)?;
    f.v = 1;
    f.entries.insert(
        name.to_owned(),
        base64::engine::general_purpose::STANDARD.encode(sealed),
    );
    store(dir, &f)
}

pub fn get(dir: &Path, name: &str) -> Result<Option<String>> {
    check_name(name)?;
    let f = load(dir)?;
    let Some(b64) = f.entries.get(name) else {
        return Ok(None);
    };
    let sealed = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .context("vault entry is damaged")?;
    let plain = dpapi::unprotect(&sealed, LABEL).with_context(|| {
        format!("could not unseal {name:?} (was it saved by another Windows user?)")
    })?;
    Ok(Some(
        String::from_utf8(plain).context("vault entry is not text")?,
    ))
}

pub fn remove(dir: &Path, name: &str) -> Result<bool> {
    check_name(name)?;
    let mut f = load(dir)?;
    let had = f.entries.remove(name).is_some();
    if had {
        store(dir, &f)?;
    }
    Ok(had)
}

pub fn names(dir: &Path) -> Result<Vec<String>> {
    Ok(load(dir)?.entries.into_keys().collect())
}

mod dpapi {
    use anyhow::{Context, Result};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        }
    }

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe {
            let _ = LocalFree(HLOCAL(out.pbData as _));
        }
        v
    }

    pub fn protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>> {
        let input = blob(data);
        let ent = blob(entropy);
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                Some(&ent),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
        .context("Windows DPAPI could not seal the secret")?;
        Ok(take(out))
    }

    pub fn unprotect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>> {
        let input = blob(data);
        let ent = blob(entropy);
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(
                &input,
                None,
                Some(&ent),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
        .context("Windows DPAPI could not unseal the secret")?;
        Ok(take(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_round_trip_and_label_binding() {
        let dir = std::env::temp_dir().join(format!("ghost-vault-{}", uuid::Uuid::new_v4()));
        assert!(set(&dir, "Bad Name", "x").is_err());
        set(&dir, "anthropic", "  sk-ant-test-123  ").unwrap();
        assert_eq!(
            get(&dir, "anthropic").unwrap().as_deref(),
            Some("sk-ant-test-123")
        );
        set(&dir, "nvidia", "\u{feff}nvapi-abc123\r\n").unwrap();
        assert_eq!(
            get(&dir, "nvidia").unwrap().as_deref(),
            Some("nvapi-abc123"),
            "BOM from a PowerShell pipe is stripped"
        );
        remove(&dir, "nvidia").unwrap();
        let raw = std::fs::read_to_string(path(&dir)).unwrap();
        assert!(
            !raw.contains("sk-ant-test-123"),
            "stored sealed, never in plain text"
        );
        let sealed = dpapi::protect(b"x", LABEL).unwrap();
        assert!(
            dpapi::unprotect(&sealed, b"other-label").is_err(),
            "the label binds the ciphertext"
        );
        assert_eq!(names(&dir).unwrap(), vec!["anthropic".to_owned()]);
        assert!(remove(&dir, "anthropic").unwrap());
        assert_eq!(get(&dir, "anthropic").unwrap(), None);
        // What is saved for one Ghost folder is no key of another one.
        set(&dir, "telegram", "made-up-token").unwrap();
        assert_eq!(get(&dir.join("other"), "telegram").unwrap(), None);
        std::fs::remove_dir_all(dir).ok();
    }
}
