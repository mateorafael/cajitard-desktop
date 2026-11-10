//! The owner's own signing certificate (.p12), ported from `security/CertStore.kt`.
//! The private key goes into the OS keychain (Windows Credential Manager / macOS Keychain); the .p12 bytes and the password are
//! never written to disk or the database. Nothing is embedded in the app.
use super::sign::{cert_validity_ms, RsaSigner};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
pub struct CertInfo { pub subject: String, pub issuer: String, pub not_after_ms: i64 }
impl CertInfo {
    pub fn of(der: &[u8]) -> Result<CertInfo> {
        let (_, c) = x509_parser::parse_x509_certificate(der).map_err(|e| anyhow!("cert: {e}"))?;
        Ok(CertInfo { subject: c.subject().to_string(), issuer: c.issuer().to_string(), not_after_ms: c.validity().not_after.timestamp() * 1000 })
    }
    pub fn expires_ymd(&self) -> String { crate::core::ids::iso_of(self.not_after_ms)[..10].to_string() }
}

/// Error keys match the Android ones (cert_err_nokey / expired / password / generic).
#[derive(Debug, PartialEq)]
pub struct ImportError { pub key: &'static str, pub detail: Option<String> }

pub struct Parsed { pub pkcs8: Vec<u8>, pub cert_der: Vec<u8>, pub info: CertInfo }

/// Opens a .p12/.pfx (PBES2/AES or legacy 3DES/RC2) and checks the leaf certificate is valid now.
pub fn parse_p12(p12: &[u8], password: &str, now_ms: i64) -> Result<Parsed, ImportError> {
    let ks = p12_keystore::KeyStore::from_pkcs12(p12, password).map_err(|e| ImportError { key: "cert_err_password", detail: Some(e.to_string()) })?;
    let (_, chain) = ks.private_key_chain().ok_or(ImportError { key: "cert_err_nokey", detail: None })?;
    let leaf = chain.chain().first().ok_or(ImportError { key: "cert_err_nokey", detail: None })?.as_der().to_vec();
    let generic = |e: anyhow::Error| ImportError { key: "cert_err_generic", detail: Some(e.to_string()) };
    let (nb, na) = cert_validity_ms(&leaf).map_err(generic)?;
    if now_ms > na { return Err(ImportError { key: "cert_err_expired", detail: None }); }
    if now_ms < nb { return Err(ImportError { key: "cert_err_generic", detail: Some("not yet valid".into()) }); }
    RsaSigner::from_pkcs8(chain.key(), leaf.clone()).map_err(generic)?; // must be an RSA key we can sign with
    Ok(Parsed { pkcs8: chain.key().to_vec(), info: CertInfo::of(&leaf).map_err(generic)?, cert_der: leaf })
}

/// Where secrets live. Real builds: the OS keychain. Tests / screenshots: memory.
pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Option<Vec<u8>>;
    fn set(&self, name: &str, v: &[u8]) -> Result<()>;
    fn delete(&self, name: &str);
}

#[derive(Default)]
pub struct MemStore(Mutex<HashMap<String, Vec<u8>>>);
impl SecretStore for MemStore {
    fn get(&self, n: &str) -> Option<Vec<u8>> { self.0.lock().unwrap().get(n).cloned() }
    fn set(&self, n: &str, v: &[u8]) -> Result<()> { self.0.lock().unwrap().insert(n.into(), v.to_vec()); Ok(()) }
    fn delete(&self, n: &str) { self.0.lock().unwrap().remove(n); }
}

/// Windows Credential Manager / macOS Keychain, service "CajitaRD".
#[cfg(any(windows, target_os = "macos"))]
pub struct KeychainStore;
#[cfg(any(windows, target_os = "macos"))]
impl SecretStore for KeychainStore {
    fn get(&self, n: &str) -> Option<Vec<u8>> { keyring::Entry::new("CajitaRD", n).ok()?.get_secret().ok() }
    fn set(&self, n: &str, v: &[u8]) -> Result<()> { keyring::Entry::new("CajitaRD", n)?.set_secret(v).map_err(|e| anyhow!("keychain: {e}")) }
    fn delete(&self, n: &str) { if let Ok(e) = keyring::Entry::new("CajitaRD", n) { let _ = e.delete_credential(); } }
}

/// Remembers what was read from / written to the keychain so the UI does not hit the OS keychain on every repaint.
pub struct Cached<S: SecretStore> { inner: S, cache: Mutex<HashMap<String, Option<Vec<u8>>>> }
impl<S: SecretStore> Cached<S> { pub fn new(inner: S) -> Self { Cached { inner, cache: Mutex::new(HashMap::new()) } } }
impl<S: SecretStore> SecretStore for Cached<S> {
    fn get(&self, n: &str) -> Option<Vec<u8>> {
        if let Some(v) = self.cache.lock().unwrap().get(n) { return v.clone(); }
        let v = self.inner.get(n); self.cache.lock().unwrap().insert(n.into(), v.clone()); v
    }
    fn set(&self, n: &str, v: &[u8]) -> Result<()> { self.inner.set(n, v)?; self.cache.lock().unwrap().insert(n.into(), Some(v.to_vec())); Ok(()) }
    fn delete(&self, n: &str) { self.inner.delete(n); self.cache.lock().unwrap().insert(n.into(), None); }
}

/// The platform store: the OS keychain on Windows and Mac; memory elsewhere (the Linux build is only for tests and screenshots).
pub fn platform_store() -> Arc<dyn SecretStore> {
    #[cfg(any(windows, target_os = "macos"))] { Arc::new(Cached::new(KeychainStore)) }
    #[cfg(not(any(windows, target_os = "macos")))] { Arc::new(MemStore::default()) }
}

const KEY: &str = "ecf_signing_key";
const CERT: &str = "ecf_signing_cert";

#[derive(Clone)]
pub struct CertStore { store: Arc<dyn SecretStore> }
impl CertStore {
    pub fn new(store: Arc<dyn SecretStore>) -> Self { CertStore { store } }
    pub fn memory() -> Self { Self::new(Arc::new(MemStore::default())) }
    /// The password is used once and dropped; only the key (PKCS#8) and the public certificate are stored, in the keychain.
    pub fn import(&self, p12: &[u8], password: String, now_ms: i64) -> Result<CertInfo, ImportError> {
        let r = parse_p12(p12, &password, now_ms);
        drop(password);
        let p = r?;
        let fail = |e: anyhow::Error| ImportError { key: "cert_err_generic", detail: Some(e.to_string()) };
        self.store.set(KEY, &p.pkcs8).map_err(fail)?;
        if let Err(e) = self.store.set(CERT, &p.cert_der) { self.store.delete(KEY); return Err(fail(e)); }
        Ok(p.info)
    }
    pub fn has(&self) -> bool { self.store.get(KEY).is_some() && self.store.get(CERT).is_some() }
    pub fn cert_der(&self) -> Option<Vec<u8>> { self.store.get(CERT) }
    pub fn info(&self) -> Option<CertInfo> { self.cert_der().and_then(|d| CertInfo::of(&d).ok()) }
    pub fn signer(&self) -> Result<RsaSigner> {
        let (k, c) = (self.store.get(KEY).ok_or_else(|| anyhow!("No signing certificate installed"))?, self.cert_der().ok_or_else(|| anyhow!("no certificate"))?);
        RsaSigner::from_pkcs8(&k, c)
    }
    pub fn remove(&self) { self.store.delete(KEY); self.store.delete(CERT); }
    // small secrets (provider API key) live in the keychain too
    pub fn put_secret(&self, name: &str, v: &str) -> Result<()> { self.store.set(&format!("secret.{name}"), v.as_bytes()) }
    pub fn delete_secret(&self, name: &str) { self.store.delete(&format!("secret.{name}")) }
    pub fn secret(&self, name: &str) -> Option<String> { self.store.get(&format!("secret.{name}")).and_then(|b| String::from_utf8(b).ok()) }
}
