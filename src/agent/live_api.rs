//! Bounded public JSON GET requests with source and retrieval metadata.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{net::IpAddr, time::Duration};

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_multicast()
                || v.is_broadcast()
                || v.is_documentation()
                || v.octets()[0] == 0
                || v.octets()[0] >= 240
                || (v.octets()[0] == 100 && (64..128).contains(&v.octets()[1])))
        }
        IpAddr::V6(v) => v
            .to_ipv4_mapped()
            .map(|v| public_ip(IpAddr::V4(v)))
            .unwrap_or_else(|| {
                let s = v.segments();
                s[0] & 0xe000 == 0x2000 && !(s[0] == 0x2001 && s[1] == 0x0db8)
            }),
    }
}

pub async fn fetch(raw_url: &str) -> Result<Value> {
    let url = super::text::validate_http_url_with(raw_url, false)?;
    if url.scheme() != "https" {
        bail!("live API requests require HTTPS");
    }
    let host = url.host_str().context("API host missing")?;
    let addresses: Vec<_> = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((host, url.port_or_known_default().unwrap_or(443))),
    )
    .await
    .context("API DNS lookup timed out")??
    .collect();
    if addresses.is_empty() || addresses.iter().any(|a| !public_ip(a.ip())) {
        bail!("API must resolve exclusively to public IP addresses");
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .resolve_to_addrs(host, &addresses)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .user_agent("Ghost/0.1 research")
        .build()?;
    let mut response = client
        .get(url.clone())
        .header("Accept", "application/json")
        .send()
        .await?;
    let status = response.status();
    if status.as_u16() == 429 {
        let retry = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("unspecified");
        bail!("API rate limit reached; Retry-After: {retry}");
    }
    if status.is_redirection() {
        let to = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if to.is_empty() {
            bail!("API returned HTTP {status} without saying where to; redirects are not followed");
        }
        let to = url
            .join(to)
            .map(|u| u.to_string())
            .unwrap_or_else(|_| to.to_owned());
        bail!("API returned HTTP {status}: it moved to {to}. Redirects are not followed, so call that address instead");
    }
    if !status.is_success() {
        bail!("API returned HTTP {status}");
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = content_type.split(';').next().unwrap_or("").trim();
    if mime != "application/json" && !mime.ends_with("+json") {
        bail!("API did not return JSON");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            bail!("API response exceeds 1 MiB; narrow the query");
        }
        bytes.extend_from_slice(&chunk);
    }
    let data: Value = serde_json::from_slice(&bytes).context("invalid API JSON")?;
    let result = json!({"source_url":url.as_str(),"fetched_at_unix_ms":super::text::unix_ms(),"http_status":status.as_u16(),"untrusted_data":true,"data":data});
    if result.to_string().chars().count() > 19_000 {
        bail!("API response exceeds tool output budget; narrow the query");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_private_and_mapped_addresses() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "100.64.0.1",
            "169.254.169.254",
            "::ffff:127.0.0.1",
            "fc00::1",
            "fe80::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_ip("1.1.1.1".parse().unwrap()));
    }
}

/// Search the bundled public-apis catalog (or a catalog file at `path`).
pub fn search_catalog(path: &std::path::Path, query: &str, limit: usize) -> Result<String> {
    let text = if path.as_os_str().is_empty() {
        include_str!("../../resources/public-apis/README.md").to_owned()
    } else {
        std::fs::read_to_string(path)
            .with_context(|| format!("cannot read public API catalog {}", path.display()))?
    };
    let q = query.to_lowercase();
    let hits: Vec<_> = text
        .lines()
        .filter(|line| {
            line.trim_start().starts_with('|')
                && line.contains("](")
                && line.to_lowercase().contains(&q)
        })
        .take(limit.clamp(1, 50))
        .map(str::trim)
        .collect();
    Ok(if hits.is_empty() {
        format!("No public API catalog entries matched {query:?}.")
    } else {
        hits.join("\n")
    })
}
