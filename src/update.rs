//! In-app update check against the free Cloudflare relay manifest (the Android app keeps using latest.json).
//! desktop.json = { "windows": {versionName,url,sha256,size,notes}, "mac": {...} }
use anyhow::Result;
use serde::Deserialize;

pub const MANIFEST_URL: &str = "https://cajitard-relay.cajitard.workers.dev/app/desktop.json";

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry { pub version_name: String, pub url: String, pub sha256: String, pub size: u64, #[serde(default)] pub notes: String }

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Manifest { pub windows: Option<Entry>, pub mac: Option<Entry> }

pub fn platform() -> &'static str { if cfg!(target_os = "macos") { "mac" } else { "windows" } }

/// "0.10.2" > "0.9.9"; non-numeric parts count as 0.
pub fn newer(remote: &str, local: &str) -> bool {
    let p = |s: &str| s.trim_start_matches('v').split(['.', '-']).take(3).map(|x| x.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (mut r, mut l) = (p(remote), p(local));
    r.resize(3, 0); l.resize(3, 0);
    r > l
}

pub fn parse(json: &str, plat: &str) -> Result<Option<Entry>> {
    let m: Manifest = serde_json::from_str(json)?;
    Ok(if plat == "mac" { m.mac } else { m.windows })
}

/// Blocking; call from a worker thread.
pub fn check(local: &str) -> Result<Option<Entry>> {
    let body = ureq::get(MANIFEST_URL).timeout(std::time::Duration::from_secs(10)).call()?.into_string()?;
    Ok(parse(&body, platform())?.filter(|e| newer(&e.version_name, local)))
}

pub fn open_url(url: &str) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn versions_compare_numerically() {
        assert!(newer("0.10.0", "0.9.9")); assert!(newer("v1.0.0", "0.9.0")); assert!(!newer("0.1.0", "0.1.0")); assert!(!newer("0.0.9", "0.1.0"));
    }
    #[test] fn picks_platform_entry() {
        let j = r#"{"windows":{"versionName":"0.2.0","url":"https://x/w.exe","sha256":"ab","size":10,"notes":"n"},"mac":{"versionName":"0.2.1","url":"https://x/m.dmg","sha256":"cd","size":20}}"#;
        assert_eq!("0.2.0", parse(j, "windows").unwrap().unwrap().version_name);
        assert_eq!("", parse(j, "mac").unwrap().unwrap().notes);
    }
}
