//! Find, start or re-attach the browser (GhostTab `browser_process.rs`).
//! Chrome picks a free debugging port (`--remote-debugging-port=0`) and writes
//! it to `DevToolsActivePort` in the profile, so there is never a port clash and
//! a browser left open by an earlier Ghost run is simply re-attached.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub fn executable() -> Result<PathBuf> {
    for var in ["GHOSTTAB_BROWSER", "GHOSTTAB_CHROME"] {
        if let Some(p) = std::env::var_os(var)
            .map(PathBuf::from)
            .filter(|p| p.is_file())
        {
            return Ok(p);
        }
    }
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut candidates = vec![];
    for base in [
        env("ProgramFiles"),
        env("ProgramFiles(x86)"),
        env("LOCALAPPDATA"),
    ]
    .into_iter()
    .flatten()
    {
        candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
    }
    for base in [
        env("ProgramFiles(x86)"),
        env("ProgramFiles"),
        env("LOCALAPPDATA"),
    ]
    .into_iter()
    .flatten()
    {
        candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
    }
    candidates.push(PathBuf::from(
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
    ));
    candidates.push(PathBuf::from(
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
    ));
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .context("Chrome or Edge was not found; set GHOSTTAB_BROWSER to the browser's .exe")
}

/// The DevTools socket of a browser already running on this profile, if any.
pub fn existing(profile: &Path) -> Option<String> {
    let ws = read_port_file(profile)?;
    let port: u16 = ws
        .trim_start_matches("ws://127.0.0.1:")
        .split('/')
        .next()?
        .parse()
        .ok()?;
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(400)).ok()?;
    Some(ws)
}

fn read_port_file(profile: &Path) -> Option<String> {
    let text = std::fs::read_to_string(profile.join("DevToolsActivePort")).ok()?;
    let mut lines = text.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    path.starts_with("/devtools/browser/")
        .then(|| format!("ws://127.0.0.1:{port}{path}"))
}

fn detect_browser_version(exe: &Path) -> String {
    // Chrome on Windows places a version-named directory (e.g. "136.0.7103.93") next to chrome.exe.
    if let Some(parent) = exe.parent() {
        if let Ok(entries) = std::fs::read_dir(parent) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let s = name.to_string_lossy();
                if entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
                    && s.split('.').count() >= 3
                    && s.chars().next().is_some_and(|c| c.is_ascii_digit())
                {
                    if let Some(major) = s.split('.').next() {
                        return format!("{major}.0.0.0");
                    }
                }
            }
        }
    }
    "136.0.0.0".to_owned()
}

pub fn headless_user_agent(exe: &Path) -> String {
    let ver = detect_browser_version(exe);
    let base = format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{ver} Safari/537.36"
    );
    if exe
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().contains("msedge"))
    {
        format!("{base} Edg/{ver}")
    } else {
        base
    }
}

/// Discover unpacked extension directories (containing `manifest.json`) from
/// `GHOSTTAB_EXTENSIONS` env var and `<profile_parent>/extensions/`.
pub fn discover_unpacked_extensions(profile: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(raw) = std::env::var("GHOSTTAB_EXTENSIONS") {
        for part in raw.split([';', ',']) {
            let p = PathBuf::from(part.trim());
            if p.join("manifest.json").is_file() && !dirs.contains(&p) {
                dirs.push(p);
            }
        }
    }
    if let Some(parent) = profile.parent() {
        let ext_root = parent.join("extensions");
        if let Ok(entries) = std::fs::read_dir(ext_root) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() && p.join("manifest.json").is_file() && !dirs.contains(&p) {
                    dirs.push(p);
                }
            }
        }
    }
    dirs
}

/// Base Chromium flags for Ghost Tab with extension installation and Chrome Web Store enabled.
pub fn base_chrome_args(profile: &Path) -> Vec<String> {
    let mut args = vec![
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        "--enable-features=NetworkService,NetworkServiceInProcess".to_owned(),
        "--disable-background-timer-throttling".to_owned(),
        "--disable-backgrounding-occluded-windows".to_owned(),
        "--disable-breakpad".to_owned(),
        "--disable-session-crashed-bubble".to_owned(),
        "--disable-client-side-phishing-detection".to_owned(),
        "--disable-dev-shm-usage".to_owned(),
        "--disable-features=Translate,BlinkGenPropertyTrees".to_owned(),
        "--hide-crash-restore-bubble".to_owned(),
        "--disable-hang-monitor".to_owned(),
        "--disable-ipc-flooding-protection".to_owned(),
        "--disable-metrics-reporting".to_owned(),
        "--disable-prompt-on-repost".to_owned(),
        "--disable-renderer-backgrounding".to_owned(),
        "--disable-sync".to_owned(),
        "--disable-automation".to_owned(),
        "--enable-automation=false".to_owned(),
        "--disable-blink-features=AutomationControlled".to_owned(),
        "--enable-network-information-downlink-max".to_owned(),
        "--lang=en-US".to_owned(),
        "--password-store=basic".to_owned(),
        "--use-mock-keychain".to_owned(),
        "--force-color-profile=srgb".to_owned(),
        "--metrics-recording-only".to_owned(),
        "--noerrdialogs".to_owned(),
        "--safebrowsing-disable-auto-update".to_owned(),
    ];
    let unpacked = discover_unpacked_extensions(profile);
    if !unpacked.is_empty() {
        let joined = unpacked
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(",");
        args.push(format!("--load-extension={joined}"));
    }
    args
}

pub fn spawn(profile: &Path, headless: bool) -> Result<(Child, String)> {
    let exe = executable()?;
    std::fs::create_dir_all(profile)?;
    let _ = std::fs::remove_file(profile.join("DevToolsActivePort"));
    let mut cmd = Command::new(&exe);
    cmd.arg("--remote-debugging-port=0")
        .arg(format!("--user-data-dir={}", profile.display()))
        .args(base_chrome_args(profile))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if headless {
        // Headless Chrome exposes "HeadlessChrome/..." unless --user-agent is pinned (PinchTab launch.go).
        // Under --headless=new, swiftshader is needed so WebGL/compositor screenshots succeed without bot tells.
        let ua = headless_user_agent(&exe);
        cmd.args([
            "--headless=new",
            "--hide-scrollbars",
            "--mute-audio",
            "--disable-vulkan",
            "--use-angle=swiftshader",
            "--enable-unsafe-swiftshader",
            "--window-size=1920,1080",
        ])
        .arg(format!("--user-agent={ua}"));
    } else {
        cmd.arg("--start-maximized");
    }
    cmd.arg("about:blank");
    let mut child = cmd
        .spawn()
        .with_context(|| format!("could not start {}", exe.display()))?;
    let started = Instant::now();
    loop {
        if let Some(ws) = read_port_file(profile) {
            return Ok((child, ws));
        }
        if let Some(status) = child.try_wait()? {
            // Chrome hands the request to a window already open on this profile and exits.
            if let Some(ws) = existing(profile) {
                return Ok((child, ws));
            }
            bail!("{} exited ({status}) before it was ready; a Ghost browser window may be open without remote control. Close it and try again.", exe.display());
        }
        if started.elapsed() > Duration::from_secs(25) {
            let _ = child.kill();
            bail!("the browser did not open its control port within 25 seconds");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Probe localhost Chrome/Edge remote-debugging ports if the user started their browser with debugging enabled.
pub async fn discover_local_cdp() -> Option<(String, String)> {
    let mut endpoints: Vec<String> = Vec::new();
    for port in [9222u16, 9229u16] {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok() {
            endpoints.push(format!("http://127.0.0.1:{port}"));
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        for rel in [
            r"Google\Chrome\User Data",
            r"Microsoft\Edge\User Data",
        ] {
            if let Some(ws) = existing(&PathBuf::from(&local).join(rel)) {
                endpoints.push(ws);
            }
        }
    }
    for ep in endpoints {
        if let Ok(ws) = ws_from_endpoint(&ep).await {
            return Some((ws, ep));
        }
    }
    None
}

/// `http://host:port` (or a ws:// URL) of a browser the user started with
/// `--remote-debugging-port`, from GHOSTTAB_CDP_URL.
pub async fn ws_from_endpoint(endpoint: &str) -> Result<String> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if endpoint.starts_with("ws://") || endpoint.starts_with("wss://") {
        // Resolve bare `ws://host:port` to its browser WebSocket debugger URL if needed.
        if !endpoint.contains("/devtools/") {
            let http = if endpoint.starts_with("wss://") {
                endpoint.replacen("wss://", "https://", 1)
            } else {
                endpoint.replacen("ws://", "http://", 1)
            };
            if let Ok(resolved) = Box::pin(ws_from_endpoint(&http)).await {
                return Ok(resolved);
            }
        }
        return Ok(endpoint.to_owned());
    }
    let url = reqwest::Url::parse(endpoint).context("GHOSTTAB_CDP_URL is not a URL")?;
    let local = matches!(
        url.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    );
    if !local && std::env::var("GHOSTTAB_ALLOW_REMOTE").as_deref() != Ok("1") {
        bail!("GHOSTTAB_CDP_URL points to another computer; set GHOSTTAB_ALLOW_REMOTE=1 to use it");
    }
    let v: serde_json::Value = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()?
        .get(format!("{endpoint}/json/version"))
        .send()
        .await
        .with_context(|| format!("no browser answers at {endpoint}"))?
        .json()
        .await?;
    v["webSocketDebuggerUrl"]
        .as_str()
        .map(str::to_owned)
        .context("the browser did not report its DevTools socket")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_enabled_in_launch_args() {
        let tmp = std::env::temp_dir().join(format!("ghost_ext_test_{}", std::process::id()));
        let profile = tmp.join("browser-profile");
        let ext_dir = tmp.join("extensions").join("sample_ext");
        let ignored_dir = tmp.join("extensions").join("not_an_ext");
        let _ = std::fs::create_dir_all(&profile);
        let _ = std::fs::create_dir_all(&ext_dir);
        let _ = std::fs::create_dir_all(&ignored_dir);
        std::fs::write(
            ext_dir.join("manifest.json"),
            r#"{"manifest_version":3,"name":"TestExt","version":"1.0"}"#,
        )
        .unwrap();

        let args = base_chrome_args(&profile);
        assert!(
            !args.iter().any(|a| a == "--disable-extensions"),
            "extensions must not be disabled"
        );
        assert!(
            !args.iter().any(|a| a == "--disable-background-networking"),
            "background networking must be enabled for Web Store"
        );
        assert!(
            args.iter()
                .any(|a| a.starts_with("--load-extension=") && a.contains("sample_ext")),
            "unpacked extension should be discovered"
        );
        assert!(
            !args.iter().any(|a| a.contains("not_an_ext")),
            "folders without manifest.json must be ignored"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
