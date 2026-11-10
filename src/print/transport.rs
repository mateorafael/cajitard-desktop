//! Where printing goes (the desktop twin of PrinterTransport / BluetoothSppTransport):
//!  - `System`: any installed printer, plain text through the OS spooler (CUPS `lp` on Mac, the Windows spooler "TEXT" datatype).
//!  - `Raw`:    an ESC/POS thermal printer installed as an OS printer (USB): the bytes go untouched (CUPS `-o raw`, Windows "RAW").
//!  - `Network`: an ESC/POS printer on the LAN, TCP port 9100 (host or host:port).
use anyhow::{anyhow, bail, Result};
use std::io::Write;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target { System(String), Raw(String), Network(String) }
impl Target {
    /// From settings: printer.mode = system | raw | net, printer.name, printer.host.
    pub fn from_settings(mode: Option<&str>, name: Option<&str>, host: Option<&str>) -> Option<Target> {
        let name = name.unwrap_or("").to_string();
        match mode? {
            "system" => Some(Target::System(name)),
            "raw" => Some(Target::Raw(name)),
            "net" => host.filter(|h| !h.trim().is_empty()).map(|h| Target::Network(h.trim().into())),
            _ => None,
        }
    }
    pub fn is_escpos(&self) -> bool { !matches!(self, Target::System(_)) }
}

/// ESC/POS bytes for Raw/Network; the plain-text preview for System printers.
pub fn send(t: &Target, escpos: &[u8], text: &str) -> Result<()> {
    match t {
        Target::Network(h) => send_network(h, escpos),
        Target::Raw(n) => os::send(n, escpos, true),
        Target::System(n) => os::send(n, &latin1(&format!("{text}\n\n\n")), false),
    }
}

pub fn send_network(host: &str, bytes: &[u8]) -> Result<()> {
    use std::net::ToSocketAddrs;
    let addr = if host.contains(':') { host.to_string() } else { format!("{host}:9100") };
    let sa = addr.to_socket_addrs()?.next().ok_or_else(|| anyhow!("{addr}?"))?;
    let mut s = std::net::TcpStream::connect_timeout(&sa, Duration::from_secs(4))?;
    s.set_write_timeout(Some(Duration::from_secs(8)))?;
    s.write_all(bytes)?; s.flush()?;
    Ok(())
}

pub fn latin1(s: &str) -> Vec<u8> { s.chars().map(|c| if (c as u32) < 256 { c as u32 as u8 } else { b'?' }).collect() }

pub fn list() -> Vec<String> { os::list() }

#[cfg(not(windows))]
mod os {
    use super::*;
    use std::process::{Command, Stdio};
    pub fn list() -> Vec<String> {
        let out = Command::new("lpstat").arg("-e").output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).to_string());
        let out = out.or_else(|| Command::new("lpstat").arg("-a").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.split_whitespace().next()).collect::<Vec<_>>().join("\n")));
        out.unwrap_or_default().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
    }
    pub fn send(name: &str, bytes: &[u8], raw: bool) -> Result<()> {
        let mut c = Command::new("lp");
        if !name.is_empty() { c.args(["-d", name]); }
        if raw { c.args(["-o", "raw"]); }
        c.args(["-t", "CajitaRD"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut ch = c.spawn().map_err(|e| anyhow!("lp: {e}"))?;
        ch.stdin.take().unwrap().write_all(bytes)?;
        let o = ch.wait_with_output()?;
        if !o.status.success() { bail!("{}", String::from_utf8_lossy(&o.stderr).trim()); }
        Ok(())
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use windows_sys::Win32::Graphics::Printing::*;
    fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }
    unsafe fn from_w(p: *const u16) -> String {
        if p.is_null() { return String::new(); }
        let mut n = 0; while *p.add(n) != 0 { n += 1; }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
    pub fn default_printer() -> Option<String> {
        unsafe {
            let mut n: u32 = 0; GetDefaultPrinterW(std::ptr::null_mut(), &mut n);
            if n == 0 { return None; }
            let mut buf = vec![0u16; n as usize];
            if GetDefaultPrinterW(buf.as_mut_ptr(), &mut n) == 0 { return None; }
            Some(from_w(buf.as_ptr()))
        }
    }
    pub fn list() -> Vec<String> {
        unsafe {
            let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
            let (mut need, mut count) = (0u32, 0u32);
            EnumPrintersW(flags, std::ptr::null(), 4, std::ptr::null_mut(), 0, &mut need, &mut count);
            if need == 0 { return vec![]; }
            let mut buf = vec![0u8; need as usize];
            if EnumPrintersW(flags, std::ptr::null(), 4, buf.as_mut_ptr(), need, &mut need, &mut count) == 0 { return vec![]; }
            let p = buf.as_ptr() as *const PRINTER_INFO_4W;
            (0..count as usize).map(|i| from_w((*p.add(i)).pPrinterName)).collect()
        }
    }
    pub fn send(name: &str, bytes: &[u8], raw: bool) -> Result<()> {
        let name = if name.is_empty() { default_printer().ok_or_else(|| anyhow!("no default printer"))? } else { name.to_string() };
        unsafe {
            let wn = w(&name);
            let mut h = std::mem::zeroed();
            if OpenPrinterW(wn.as_ptr(), &mut h, std::ptr::null()) == 0 { bail!("OpenPrinter {name}: {}", std::io::Error::last_os_error()); }
            let mut doc = w("CajitaRD"); let mut dt = w(if raw { "RAW" } else { "TEXT" });
            let di = DOC_INFO_1W { pDocName: doc.as_mut_ptr(), pOutputFile: std::ptr::null_mut(), pDatatype: dt.as_mut_ptr() };
            let r = (|| -> Result<()> {
                if StartDocPrinterW(h, 1, &di as *const DOC_INFO_1W) == 0 { bail!("StartDoc: {}", std::io::Error::last_os_error()); }
                StartPagePrinter(h);
                let mut wrote = 0u32;
                let ok = WritePrinter(h, bytes.as_ptr() as *const _, bytes.len() as u32, &mut wrote);
                EndPagePrinter(h); EndDocPrinter(h);
                if ok == 0 || wrote as usize != bytes.len() { bail!("WritePrinter: {}", std::io::Error::last_os_error()); }
                Ok(())
            })();
            ClosePrinter(h);
            r
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn targets_from_settings() {
        assert_eq!(Some(Target::Network("192.168.1.50".into())), Target::from_settings(Some("net"), None, Some(" 192.168.1.50 ")));
        assert_eq!(None, Target::from_settings(Some("net"), None, Some("")));
        assert_eq!(Some(Target::Raw("POS-58".into())), Target::from_settings(Some("raw"), Some("POS-58"), None));
        assert_eq!(None, Target::from_settings(None, Some("x"), None));
        assert!(!Target::System(String::new()).is_escpos());
    }
    #[test] fn network_sends_the_bytes() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || { let (mut s, _) = l.accept().unwrap(); let mut v = vec![]; std::io::Read::read_to_end(&mut s, &mut v).unwrap(); v });
        send(&Target::Network(format!("127.0.0.1:{port}")), &[0x1B, 0x40, b'h', b'i'], "hi").unwrap();
        assert_eq!(vec![0x1B, 0x40, b'h', b'i'], h.join().unwrap());
        assert!(send_network("127.0.0.1:1", b"x").is_err());
    }
}
