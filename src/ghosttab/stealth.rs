//! PinchTab-grade stealth scripts and bot-detection evasion for GhostTab.
//!
//! Matches PinchTab's native-baseline design:
//! - NO `navigator.webdriver` JS descriptor override (`webdriverNativeStrategy`:
//!   rely on `--disable-blink-features=AutomationControlled` + `Emulation.setAutomationOverride(false)`
//!   so `navigator.hasOwnProperty('webdriver')` stays false and the prototype getter stays `[native code]`).
//! - Default `light` overlay level to avoid unmasked `chrome.runtime` Proxy `toString()` tells.
//! - Worker stealth parity script for Dedicated/Shared/Service Workers (`worker_stealth.go`).

use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

pub const POPUP_GUARD_INIT: &str = r#"(function() {
  const mergeWindowFeatures = function(features) {
    const parts = typeof features === 'string'
      ? features.split(',').map(function(part) { return String(part).trim(); }).filter(Boolean)
      : [];
    const seen = new Set(parts.map(function(part) { return part.toLowerCase(); }));
    if (!seen.has('noopener')) {
      parts.push('noopener');
    }
    if (!seen.has('noreferrer')) {
      parts.push('noreferrer');
    }
    return parts.join(',');
  };

  try {
    const originalOpen = window.open;
    if (typeof originalOpen === 'function') {
      Object.defineProperty(window, 'open', {
        configurable: true,
        writable: true,
        value: function(url, target, features) {
          return originalOpen.call(window, url, target, mergeWindowFeatures(features));
        }
      });
    }
  } catch (_) {}

  try {
    Object.defineProperty(window, 'opener', {
      configurable: true,
      get: function() { return null; },
      set: function() { return true; }
    });
  } catch (_) {
    try {
      window.opener = null;
    } catch (_) {}
  }
})();"#;

pub const PINCHTAB_STEALTH_CORE: &str = include_str!("stealth.js");

fn runtime_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_nanos() as u64) % 1_000_000_000)
        .unwrap_or(42)
}

pub fn build_stealth_script(headless: bool, user_agent: Option<&str>) -> String {
    let seed = runtime_seed();
    let profile = match user_agent.filter(|s| !s.trim().is_empty()) {
        Some(ua) => json!({
            "userAgent": ua,
            "language": "en-US",
            "languages": ["en-US", "en"],
            "navigatorPlatform": "Win32",
        }),
        None => json!({
            "language": "en-US",
            "languages": ["en-US", "en"],
            "navigatorPlatform": "Win32",
        }),
    };
    format!(
        "var __pinchtab_seed = {seed};\n\
         var __pinchtab_stealth_level = 'light';\n\
         var __pinchtab_headless = {headless};\n\
         var __pinchtab_profile = {profile};\n\
         {PINCHTAB_STEALTH_CORE}\n\
         {POPUP_GUARD_INIT}"
    )
}

/// Worker stealth parity script matching PinchTab `internal/bridge/worker_stealth.go`.
pub fn build_worker_stealth_script(launch_ua: Option<&str>) -> String {
    let ua_json = serde_json::to_string(launch_ua.unwrap_or("")).unwrap_or_else(|_| "\"\"".into());
    let platform_json = if launch_ua.is_some_and(|u| !u.trim().is_empty()) {
        "\"Win32\""
    } else {
        "\"\""
    };
    format!(
        r#"(() => {{
  try {{
    const nav = self.navigator;
    if (!nav) return;
    const target = Object.getPrototypeOf(nav) || nav;
    const define = (name, getter) => {{
      try {{ Object.defineProperty(target, name, {{ get: getter, configurable: true }}); }} catch (e) {{}}
      try {{ Object.defineProperty(nav, name, {{ get: getter, configurable: true }}); }} catch (e) {{}}
    }};
    const ua = {ua_json} || nav.userAgent || '';
    const platform = {platform_json} || nav.platform || '';
    const language = 'en-US';
    const languages = ['en-US', 'en'];
    if (ua) define('userAgent', () => ua);
    if (platform) define('platform', () => platform);
    define('language', () => language);
    define('languages', () => languages.slice());
    if (nav.webdriver !== false) define('webdriver', () => false);
  }} catch (e) {{}}
}})()"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stealth_script_matches_pinchtab_light_native_baseline() {
        let script = build_stealth_script(true, Some("Mozilla/5.0 Chrome/136.0.0.0 Safari/537.36"));
        assert!(script.contains("__pinchtab_stealth_level = 'light'"));
        assert!(script.contains("__pinchtab_headless = true"));
        assert!(script.contains("Chrome/136.0.0.0"));
        assert!(!script.contains("get: () => undefined"));

        let w = build_worker_stealth_script(Some("Mozilla/5.0 Chrome/136.0.0.0 Safari/537.36"));
        assert!(w.contains("self.navigator"));
        assert!(w.contains("webdriver"));
    }
}
