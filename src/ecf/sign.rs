//! XMLDSig signer/verifier, ported 1:1 from `ecf/Signing.kt` and `relay/XmlSig.kt`.
//! Enveloped signature, inclusive C14N, RSA-SHA256, SHA-256 digest, Reference URI="" (DGII "Firmado de e-CF").
//! Works because our builder emits XML that is already canonical; checked in tests with the JDK's standard XML-DSig validator.
use anyhow::{anyhow, bail, ensure, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use regex::Regex;
use rsa::pkcs1v15::{Signature, SigningKey, VerifyingKey};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::signature::{SignatureEncoding, Signer as _, Verifier as _};
use rsa::{RsaPrivateKey, RsaPublicKey};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub struct Signed { pub xml: String, pub signature_value: String, pub security_code: String }

/// Pluggable XML signer. `canonical_xml` must be the C14N form (builder output); `root_tag` is the document element.
pub trait XmlSigner { fn sign(&self, canonical_xml: &str, root_tag: &str) -> Result<Signed>; }

pub const DSIG: &str = "http://www.w3.org/2000/09/xmldsig#";

pub struct RsaSigner { key: SigningKey<Sha256>, cert_der: Vec<u8> }
impl RsaSigner {
    pub fn new(key: RsaPrivateKey, cert_der: Vec<u8>) -> Self { RsaSigner { key: SigningKey::<Sha256>::new(key), cert_der } }
    pub fn from_pkcs8(pkcs8_der: &[u8], cert_der: Vec<u8>) -> Result<Self> {
        Ok(Self::new(RsaPrivateKey::from_pkcs8_der(pkcs8_der).map_err(|e| anyhow!("private key: {e}"))?, cert_der))
    }
    /// Plain SHA256withRSA (PKCS#1 v1.5) over arbitrary bytes. Used to prove RNC ownership to the relay (Suscripción).
    pub fn sign_raw(&self, msg: &[u8]) -> Vec<u8> { self.key.sign(msg).to_vec() }
    pub fn cert_der(&self) -> &[u8] { &self.cert_der }
}
impl XmlSigner for RsaSigner {
    fn sign(&self, canonical_xml: &str, root_tag: &str) -> Result<Signed> {
        let digest = B64.encode(Sha256::digest(canonical_xml.as_bytes()));
        let si_body = format!("<CanonicalizationMethod Algorithm=\"http://www.w3.org/TR/2001/REC-xml-c14n-20010315\"></CanonicalizationMethod>\
<SignatureMethod Algorithm=\"http://www.w3.org/2001/04/xmldsig-more#rsa-sha256\"></SignatureMethod>\
<Reference URI=\"\"><Transforms><Transform Algorithm=\"http://www.w3.org/2000/09/xmldsig#enveloped-signature\"></Transform></Transforms>\
<DigestMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#sha256\"></DigestMethod><DigestValue>{digest}</DigestValue></Reference>");
        let si_canonical = format!("<SignedInfo xmlns=\"{DSIG}\">{si_body}</SignedInfo>");
        let sv = B64.encode(self.key.sign(si_canonical.as_bytes()).to_bytes());
        let block = format!("<Signature xmlns=\"{DSIG}\"><SignedInfo>{si_body}</SignedInfo><SignatureValue>{sv}</SignatureValue>\
<KeyInfo><X509Data><X509Certificate>{}</X509Certificate></X509Data></KeyInfo></Signature>", B64.encode(&self.cert_der));
        let end = format!("</{root_tag}>");
        ensure!(canonical_xml.ends_with(&end), "document does not end with {end}");
        let xml = format!("{}{block}{end}", &canonical_xml[..canonical_xml.len() - end.len()]);
        Ok(Signed { xml, security_code: security_code(&sv), signature_value: sv })
    }
}

/// CodigoSeguridad = "primeros seis dígitos del hash del SignatureValue". Interpreted as the first 6 chars of SignatureValue (UNVERIFIED).
pub fn security_code(signature_value: &str) -> String { signature_value.chars().take(6).collect() }

/// Placeholder used when no certificate is installed. Never produces a fiscally valid document.
pub struct NoSigner;
impl XmlSigner for NoSigner { fn sign(&self, _: &str, _: &str) -> Result<Signed> { bail!("No signing certificate installed") } }

/// Runtime structure check (Android has no XSD validator either; the official XSDs are checked in tests).
pub fn structural_errors(xml: &str, typ: i64) -> Vec<String> {
    let mut e: Vec<String> = ["Version", "TipoeCF", "eNCF", "RNCEmisor", "RazonSocialEmisor", "FechaEmision", "MontoTotal", "DetallesItems"]
        .iter().filter(|t| !xml.contains(&format!("<{t}>"))).map(|t| format!("missing {t}")).collect();
    if typ == 31 && !xml.contains("<RNCComprador>") { e.push("missing RNCComprador".into()); }
    if typ == 34 && !xml.contains("<NCFModificado>") { e.push("missing NCFModificado".into()); }
    e
}

// ---------------- verifier ----------------
#[derive(Clone, Debug)]
pub struct Verified { pub ok: bool, pub reason: Option<&'static str>, pub cert_der: Option<Vec<u8>> }
fn res(ok: bool, reason: Option<&'static str>, cert: Option<Vec<u8>>) -> Verified { Verified { ok, reason, cert_der: cert } }

pub fn strip_decl(xml: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)^\x{FEFF}?\s*<\?xml[^>]*\?>\s*").unwrap()).replace(xml, "").into_owned()
}
pub fn tag(xml: &str, name: &str) -> Option<String> {
    let r = Regex::new(&format!(r"<(?:[\w-]+:)?{name}(?:\s[^>]*)?>([\s\S]*?)</(?:[\w-]+:)?{name}>")).ok()?;
    r.captures(xml).map(|c| c[1].trim().to_string())
}

/// Validity window of a DER certificate, as epoch ms.
pub fn cert_validity_ms(der: &[u8]) -> Result<(i64, i64)> {
    let (_, c) = x509_parser::parse_x509_certificate(der).map_err(|e| anyhow!("cert: {e}"))?;
    Ok((c.validity().not_before.timestamp() * 1000, c.validity().not_after.timestamp() * 1000))
}
pub fn cert_public_key(der: &[u8]) -> Result<RsaPublicKey> {
    let (_, c) = x509_parser::parse_x509_certificate(der).map_err(|e| anyhow!("cert: {e}"))?;
    RsaPublicKey::from_public_key_der(c.public_key().raw).map_err(|e| anyhow!("public key: {e}"))
}

/// Verifies an enveloped XMLDSig (RSA-SHA256, SHA-256, URI="") when the document is already canonical.
/// LIMITATION (as on Android): no full C14N, so a valid signature with other whitespace/attribute order can fail as "digest".
pub fn verify(xml: &str, now_ms: i64) -> Verified {
    let body = strip_decl(xml);
    static SIG: OnceLock<Regex> = OnceLock::new();
    static SI: OnceLock<Regex> = OnceLock::new();
    let Some(m) = SIG.get_or_init(|| Regex::new(r"<Signature\b[\s\S]*</Signature>").unwrap()).find(&body) else { return res(false, Some("sin_firma"), None) };
    let sig = m.as_str();
    let unsigned = format!("{}{}", &body[..m.start()], &body[m.end()..]);
    let (digest, sv, cert_b64) = (tag(sig, "DigestValue"), tag(sig, "SignatureValue"), tag(sig, "X509Certificate"));
    let si = SI.get_or_init(|| Regex::new(r"<SignedInfo\b[\s\S]*?</SignedInfo>").unwrap()).find(sig).map(|m| m.as_str().to_string());
    let (Some(digest), Some(sv), Some(cert_b64), Some(mut si)) = (digest, sv, cert_b64, si) else { return res(false, Some("firma_incompleta"), None) };
    if !si.starts_with("<SignedInfo xmlns=") { si = si.replacen("<SignedInfo", &format!("<SignedInfo xmlns=\"{DSIG}\""), 1); }
    let calc = B64.encode(Sha256::digest(unsigned.as_bytes()));
    if calc != digest.chars().filter(|c| !c.is_whitespace()).collect::<String>() { return res(false, Some("digest"), None); }
    let mime = |s: &str| B64.decode(s.chars().filter(|c| !c.is_whitespace()).collect::<String>());
    let Ok(cert) = mime(&cert_b64) else { return res(false, Some("certificado"), None) };
    let Ok(pk) = cert_public_key(&cert) else { return res(false, Some("certificado"), None) };
    let ok = mime(&sv).ok().and_then(|b| Signature::try_from(b.as_slice()).ok())
        .is_some_and(|s| VerifyingKey::<Sha256>::new(pk).verify(si.as_bytes(), &s).is_ok());
    if !ok { return res(false, Some("firma"), None); }
    match cert_validity_ms(&cert) {
        Ok((nb, na)) if now_ms >= nb && now_ms <= na => res(true, None, Some(cert)),
        _ => res(false, Some("certificado_vencido"), Some(cert)),
    }
}
