//! In-app update check against the free Cloudflare relay manifest (the Android app keeps using latest.json).
//! desktop.json = { "windows": {versionName,url,sha256,size,notes}, "mac": {...} }
use anyhow::{anyhow, bail, Result};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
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

// ---------------------------------------------------------------- over-the-air install (download -> sha256 -> install -> restart)
/// The downloaded file does not match the sha256 in desktop.json: it is deleted and NOTHING is installed.
#[derive(Debug)]
pub struct VerifyError;
impl std::fmt::Display for VerifyError { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "sha256 mismatch") } }
impl std::error::Error for VerifyError {}
/// The app is not running from an installed .app bundle (dev run, or not a Mac): fall back to the browser.
#[derive(Debug)]
pub struct NotInstalled;
impl std::fmt::Display for NotInstalled { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "not running from an installed bundle") } }
impl std::error::Error for NotInstalled {}

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }
pub fn sha256_file(p: &Path) -> Result<String> {
    let mut f = std::fs::File::open(p)?; let mut h = Sha256::new(); let mut buf = vec![0u8; 1 << 16];
    loop { let n = f.read(&mut buf)?; if n == 0 { break; } h.update(&buf[..n]); }
    Ok(hex(&h.finalize()))
}
/// Case-insensitive compare against a well-formed (64 hex chars) expected digest. Anything else is a mismatch.
pub fn sha_matches(actual: &str, expected: &str) -> bool {
    let e = expected.trim();
    e.len() == 64 && e.bytes().all(|b| b.is_ascii_hexdigit()) && actual.len() == 64 && actual.eq_ignore_ascii_case(e)
}
pub fn verify(p: &Path, expected: &str) -> Result<()> {
    if sha_matches(&sha256_file(p)?, expected) { Ok(()) } else { Err(VerifyError.into()) }
}
/// https only (loopback http is allowed so the tests can serve a file).
pub fn url_ok(u: &str) -> bool { u.starts_with("https://") || u.starts_with("http://127.0.0.1") }
fn safe_name(url: &str) -> String {
    let n: String = url.rsplit('/').next().unwrap_or("update").split('?').next().unwrap_or("update").chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    if n.is_empty() { "update.bin".into() } else { n }
}
/// Downloads `e.url` into `dir`, checks the size and the sha256 from desktop.json. On any mismatch the file is deleted. `progress(done, total)`.
pub fn download(e: &Entry, dir: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf> {
    if !url_ok(&e.url) { bail!("update URL must be https"); }
    std::fs::create_dir_all(dir)?;
    let dest = dir.join(safe_name(&e.url));
    let _ = std::fs::remove_file(&dest);
    let res = (|| -> Result<()> {
        let r = ureq::get(&e.url).timeout(std::time::Duration::from_secs(600)).call().map_err(|x| anyhow!("download: {x}"))?;
        let mut rd = r.into_reader(); let mut out = std::fs::File::create(&dest)?; let mut buf = vec![0u8; 1 << 16]; let mut done = 0u64;
        loop {
            let n = rd.read(&mut buf)?; if n == 0 { break; }
            out.write_all(&buf[..n])?; done += n as u64; progress(done, e.size);
            if e.size > 0 && done > e.size { bail!("download larger than announced"); }
        }
        out.flush()?;
        if e.size > 0 && done != e.size { bail!("download incomplete ({done} of {} bytes)", e.size); }
        Ok(())
    })();
    if let Err(x) = res { let _ = std::fs::remove_file(&dest); return Err(x); }
    if let Err(x) = verify(&dest, &e.sha256) { let _ = std::fs::remove_file(&dest); return Err(x); }
    Ok(dest)
}

/// `/Applications/CajitaRD.app/Contents/MacOS/cajitard` -> `/Applications/CajitaRD.app`
pub fn mac_bundle_of(exe: &Path) -> Option<PathBuf> { exe.ancestors().find(|a| a.extension().is_some_and(|x| x == "app")).map(|p| p.to_path_buf()) }

/// Helper run after the app quits: mount the dmg, swap the bundle in place (rolls back on failure), clear quarantine, relaunch.
pub const MAC_SCRIPT: &str = r#"PID="$1"; DMG="$2"; APP="$3"
while kill -0 "$PID" 2>/dev/null; do sleep 0.3; done
if [ ! -w "$(dirname "$APP")" ]; then open "$DMG"; exit 0; fi
MNT=$(mktemp -d /tmp/cajita-mnt.XXXXXX)
if hdiutil attach -nobrowse -readonly -mountpoint "$MNT" "$DMG" >/dev/null 2>&1; then
  SRC="$MNT/CajitaRD.app"; NEW="$APP.new"; OLD="$APP.old"
  if [ -d "$SRC" ]; then
    rm -rf "$NEW" "$OLD"
    if ditto "$SRC" "$NEW"; then
      xattr -dr com.apple.quarantine "$NEW" 2>/dev/null
      if mv "$APP" "$OLD"; then
        if mv "$NEW" "$APP"; then rm -rf "$OLD"; else mv "$OLD" "$APP"; fi
      fi
    fi
    rm -rf "$NEW"
  fi
  hdiutil detach "$MNT" -force >/dev/null 2>&1
  rm -f "$DMG"
fi
rmdir "$MNT" 2>/dev/null
xattr -dr com.apple.quarantine "$APP" 2>/dev/null
open -n "$APP"
"#;

/// cmd.exe line: wait for the app to exit, run the NSIS setup silently (per-user, no admin), start the installed app, delete the setup.
pub fn windows_cmdline(setup: &Path, installed_exe: &str) -> String {
    format!("ping -n 3 127.0.0.1 >nul & \"{}\" /S & start \"\" \"{}\" & del \"{}\"", setup.display(), installed_exe, setup.display())
}

/// Starts the platform installer in the background. The caller must exit the app right after `Ok`.
pub fn install_and_restart(file: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let exe = std::env::current_exe()?;
        let app = mac_bundle_of(&exe).ok_or(NotInstalled)?;
        std::process::Command::new("/bin/sh").arg("-c").arg(MAC_SCRIPT).arg("cajita-update").arg(std::process::id().to_string()).arg(file).arg(app)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let installed = format!("{}\\Programs\\CajitaRD\\CajitaRD.exe", std::env::var("LOCALAPPDATA").unwrap_or_default());
        std::process::Command::new("cmd").raw_arg(format!("/C \"{}\"", windows_cmdline(file, &installed)))
            .creation_flags(0x0800_0000 | 0x0000_0008).spawn()?; // CREATE_NO_WINDOW | DETACHED_PROCESS
        return Ok(());
    }
    #[allow(unreachable_code)]
    { let _ = file; Err(NotInstalled.into()) }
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
    #[test] fn version_compare_edge_cases() {
        assert!(newer("0.5.10", "0.5.9")); assert!(newer("0.5.2", "0.5.1")); assert!(newer("0.6.0", "0.5.99")); assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.5.1", "0.5.1")); assert!(!newer("v0.5.1", "0.5.1")); assert!(!newer("0.5.0", "0.5.1")); assert!(!newer("0.4.9", "0.5.0"));
        assert!(newer("0.5.1", "0.5")); assert!(!newer("garbage", "0.0.1"));
    }
    fn tmpdir(n: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("cajita-upd-{n}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d }
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"; // sha256("abc")
    #[test] fn sha_check_accepts_only_the_exact_digest() {
        let d = tmpdir("sha"); let f = d.join("a.bin"); std::fs::write(&f, b"abc").unwrap();
        assert_eq!(sha256_file(&f).unwrap(), ABC);
        assert!(verify(&f, ABC).is_ok()); assert!(verify(&f, &ABC.to_uppercase()).is_ok()); assert!(verify(&f, &format!("  {ABC}\n")).is_ok());
        let bad = "0".repeat(64);
        for e in [bad.as_str(), "", "abc", &ABC[..63], &format!("{ABC}0"), "zz7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"] {
            assert!(verify(&f, e).unwrap_err().downcast_ref::<VerifyError>().is_some(), "must reject {e:?}");
        }
    }
    fn serve(body: &'static [u8]) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || { for s in l.incoming().flatten().take(4) { let mut s = s; let mut b = [0u8; 2048]; let _ = s.read(&mut b);
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()); let _ = s.write_all(body); } });
        format!("http://127.0.0.1:{port}/CajitaRD-0.5.2-mac-universal.dmg?x=1")
    }
    fn entry(url: String, sha: &str, size: u64) -> Entry { Entry { version_name: "0.5.2".into(), url, sha256: sha.into(), size, notes: String::new() } }
    #[test] fn download_verifies_sha_and_deletes_a_tampered_file() {
        let d = tmpdir("dl");
        let url = serve(b"abc");
        let mut last = (0, 0);
        let p = download(&entry(url.clone(), ABC, 3), &d, &mut |a, b| last = (a, b)).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"abc"); assert_eq!(p.file_name().unwrap(), "CajitaRD-0.5.2-mac-universal.dmg"); assert_eq!(last, (3, 3));
        // wrong sha: error, file removed, nothing left to install
        let e = download(&entry(serve(b"abc"), &"1".repeat(64), 3), &d, &mut |_, _| {}).unwrap_err();
        assert!(e.downcast_ref::<VerifyError>().is_some()); assert!(!p.exists());
        // wrong size: error, file removed
        assert!(download(&entry(serve(b"abc"), ABC, 4), &d, &mut |_, _| {}).is_err()); assert!(!p.exists());
        // non-https and unreachable are refused
        assert!(download(&entry("http://example.com/x.dmg".into(), ABC, 3), &d, &mut |_, _| {}).is_err());
        assert!(download(&entry("http://127.0.0.1:1/x.dmg".into(), ABC, 3), &d, &mut |_, _| {}).is_err());
        let _ = url;
    }
    #[test] fn mac_bundle_and_windows_command() {
        assert_eq!(mac_bundle_of(Path::new("/Applications/CajitaRD.app/Contents/MacOS/cajitard")), Some(PathBuf::from("/Applications/CajitaRD.app")));
        assert_eq!(mac_bundle_of(Path::new("/Users/x/Desktop/Mi Caja/CajitaRD.app/Contents/MacOS/cajitard")), Some(PathBuf::from("/Users/x/Desktop/Mi Caja/CajitaRD.app")));
        assert_eq!(mac_bundle_of(Path::new("/home/x/target/debug/cajitard")), None);
        let c = windows_cmdline(Path::new("C:\\Temp\\CajitaRD-0.5.2-windows-x64-setup.exe"), "C:\\Users\\a\\AppData\\Local\\Programs\\CajitaRD\\CajitaRD.exe");
        assert!(c.contains("setup.exe\" /S &") && c.contains("start \"\" \"C:\\Users") && c.ends_with("setup.exe\""));
        // the mac helper keeps the safety rails: waits for the app, rolls back, clears quarantine, relaunches
        for k in ["kill -0", "xattr -dr com.apple.quarantine", "mv \"$OLD\" \"$APP\"", "open -n \"$APP\"", "hdiutil attach", "ditto"] { assert!(MAC_SCRIPT.contains(k), "{k}"); }
    }
}
