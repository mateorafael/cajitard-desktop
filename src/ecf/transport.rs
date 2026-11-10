//! Channel to the DGII (direct) or a certified provider, ported 1:1 from `ecf/Transport.kt` and `ecf/QueueEngine.kt`.
use super::sign::XmlSigner;
use regex::Regex;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum SubmitResult { Received { track_id: String, security_code: Option<String>, qr: Option<String> }, Rejected(String), Retryable(String), NotConfigured(String) }
impl SubmitResult { pub fn received(t: impl Into<String>) -> Self { SubmitResult::Received { track_id: t.into(), security_code: None, qr: None } } }
#[derive(Clone, Debug, PartialEq)]
pub enum StatusResult { Accepted, AcceptedConditional, Rejected(String), Pending, Error(String) }
impl std::fmt::Display for StatusResult {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self { Self::Accepted => write!(f, "Accepted"), Self::AcceptedConditional => write!(f, "AcceptedConditional"), Self::Rejected(m) => write!(f, "Rejected(message={m})"),
            Self::Pending => write!(f, "Pending"), Self::Error(m) => write!(f, "Error(message={m})") }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct TestResult { pub ok: bool, pub steps: Vec<(String, bool)>, pub detail: String }

/// Every implementation here is UNVERIFIED against the live DGII/provider contracts.
pub trait FiscalTransport: Send {
    fn label(&self) -> &str;
    fn submit(&self, kind: &str, file_name: &str, xml: &str) -> SubmitResult;
    fn status(&self, track_id: &str) -> StatusResult;
    fn test_connection(&self) -> TestResult;
}

/// DGII endpoints. Defaults VERIFIED against "Descripción Técnica Servicios DGII": host + {testecf|certecf|ecf} + resource.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DgiiEndpoints { pub recepcion: String, pub recepcion_fc: String, pub seed: String, pub validate_seed: String, pub track_status: String }
impl DgiiEndpoints {
    pub fn env_path(env: &str) -> &'static str { match env { "TESTECF" => "testecf", "CERTECF" => "certecf", _ => "ecf" } }
    pub fn defaults(env: &str) -> Self {
        let e = Self::env_path(env);
        DgiiEndpoints {
            recepcion: format!("https://ecf.dgii.gov.do/{e}/recepcion/api/facturaselectronicas"),
            recepcion_fc: format!("https://fc.dgii.gov.do/{e}/recepcionfc/api/recepcion/ecf"),
            seed: format!("https://ecf.dgii.gov.do/{e}/autenticacion/api/autenticacion/semilla"),
            validate_seed: format!("https://ecf.dgii.gov.do/{e}/autenticacion/api/autenticacion/validarsemilla"),
            track_status: format!("https://ecf.dgii.gov.do/{e}/consultaresultado/api/consultas/estado"),
        }
    }
    /// Fills blanks (older installs saved empty URLs) with the official defaults.
    pub fn with_defaults(ep: DgiiEndpoints, env: &str) -> Self {
        let d = Self::defaults(env);
        let f = |v: String, dv: String| if v.trim().is_empty() { dv } else { v };
        let rec = f(ep.recepcion, d.recepcion.clone());
        DgiiEndpoints { recepcion: if rec.trim_end_matches('/').ends_with("/recepcion") { d.recepcion } else { rec },
            recepcion_fc: f(ep.recepcion_fc, d.recepcion_fc), seed: f(ep.seed, d.seed), validate_seed: f(ep.validate_seed, d.validate_seed), track_status: f(ep.track_status, d.track_status) }
    }
}

/// DGII validation states (Consulta Resultado): 0 no encontrado, 1 aceptado, 2 rechazado, 3 en proceso, 4 aceptado condicional.
pub fn dgii_status(body: &str) -> StatusResult {
    let code = Regex::new(r#"(?i)"codigo"\s*:\s*(\d+)"#).unwrap().captures(body).and_then(|c| c[1].parse::<i64>().ok())
        .or_else(|| Regex::new(r"<codigo>\s*(\d+)\s*</codigo>").unwrap().captures(body).and_then(|c| c[1].parse().ok()));
    let estado = json_field(body, &["estado"]).unwrap_or_default().to_lowercase();
    if code == Some(4) || estado.contains("condicional") { StatusResult::AcceptedConditional }
    else if code == Some(1) || estado == "aceptado" { StatusResult::Accepted }
    else if code == Some(2) || estado.contains("rechazado") { StatusResult::Rejected(body.chars().take(300).collect()) }
    else { StatusResult::Pending }
}

pub fn json_field(body: &str, names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| Regex::new(&format!(r#"(?i)"{n}"\s*:\s*"([^"]*)""#)).ok()?.captures(body).map(|c| c[1].to_string()))
}

pub mod http {
    use std::time::Duration;
    pub struct Resp { pub code: u16, pub body: String }
    pub fn call(method: &str, url: &str, body: Option<&[u8]>, headers: &[(&str, &str)], timeout_ms: u64) -> anyhow::Result<Resp> {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_millis(timeout_ms)).build();
        let mut r = agent.request(method, url);
        for (k, v) in headers { r = r.set(k, v); }
        let out = match body { Some(b) => r.send_bytes(b), None => r.call() };
        let resp = match out { Ok(r) => r, Err(ureq::Error::Status(_, r)) => r, Err(e) => anyhow::bail!("{e}") };
        let code = resp.status();
        Ok(Resp { code, body: resp.into_string().unwrap_or_default() })
    }
    pub fn multipart_xml(file_name: &str, xml: &str) -> (String, Vec<u8>) {
        let b = format!("----cajita{}", crate::core::ids::now_ms());
        let body = format!("--{b}\r\nContent-Disposition: form-data; name=\"xml\"; filename=\"{file_name}\"\r\nContent-Type: text/xml\r\n\r\n{xml}\r\n--{b}--\r\n");
        (format!("multipart/form-data; boundary={b}"), body.into_bytes())
    }
}

/// Mock: simulates acceptance locally so the whole flow can be exercised. Clearly not fiscal.
pub struct SimulatedTransport;
impl FiscalTransport for SimulatedTransport {
    fn label(&self) -> &str { "SIMULADO (UNVERIFIED / sin validez fiscal)" }
    fn submit(&self, _: &str, file_name: &str, _: &str) -> SubmitResult { SubmitResult::received(format!("SIM-{}", file_name.trim_end_matches(".xml"))) }
    fn status(&self, _: &str) -> StatusResult { StatusResult::Accepted }
    fn test_connection(&self) -> TestResult { TestResult { ok: true, steps: vec![("simulated".into(), true)], detail: "Simulated transport — no data leaves the device.".into() } }
}

/// Direct-to-DGII adapter: GET semilla → sign the whole SemillaModel → POST multipart "xml" to validarsemilla → bearer token.
/// Refuses to run any step whose URL is blank. Not exercised against the live DGII (needs a real certificate): UNVERIFIED end-to-end.
pub struct DgiiDirectTransport { ep: DgiiEndpoints, signer: Box<dyn XmlSigner + Send>, token: Mutex<Option<String>> }
impl DgiiDirectTransport {
    pub fn new(ep: DgiiEndpoints, signer: Box<dyn XmlSigner + Send>) -> Self { DgiiDirectTransport { ep, signer, token: Mutex::new(None) } }
    fn auth(&self) -> anyhow::Result<Option<String>> {
        if let Some(t) = self.token.lock().unwrap().clone() { return Ok(Some(t)); }
        if self.ep.seed.trim().is_empty() || self.ep.validate_seed.trim().is_empty() { return Ok(None); }
        let seed = http::call("GET", &self.ep.seed, None, &[], 20_000)?;
        anyhow::ensure!((200..300).contains(&seed.code), "seed HTTP {}", seed.code);
        let xml = seed.body.split_once("?>").map(|x| x.1).unwrap_or(&seed.body).trim().to_string();
        let root = Regex::new(r"^<([A-Za-z0-9_]+)").unwrap().captures(&xml).map(|c| c[1].to_string()).ok_or_else(|| anyhow::anyhow!("seed not XML"))?;
        let signed = self.signer.sign(&xml, &root)?.xml;
        let (ct, body) = http::multipart_xml("semilla.xml", &signed);
        let r = http::call("POST", &self.ep.validate_seed, Some(&body), &[("Content-Type", &ct)], 20_000)?;
        anyhow::ensure!((200..300).contains(&r.code), "validate seed HTTP {}", r.code);
        let t = json_field(&r.body, &["token"]);
        *self.token.lock().unwrap() = t.clone();
        Ok(t)
    }
}
impl FiscalTransport for DgiiDirectTransport {
    fn label(&self) -> &str { "DGII directo" }
    fn submit(&self, kind: &str, file_name: &str, xml: &str) -> SubmitResult {
        let url = if kind == "RFCE" { &self.ep.recepcion_fc } else { &self.ep.recepcion };
        if url.trim().is_empty() { return SubmitResult::NotConfigured(format!("endpoint for {kind} not configured")); }
        let tk = match self.auth() { Ok(Some(t)) => t, Ok(None) => return SubmitResult::NotConfigured("auth endpoints not configured".into()), Err(e) => return SubmitResult::Retryable(format!("auth: {e}")) };
        let (ct, body) = http::multipart_xml(file_name, xml);
        let bearer = format!("Bearer {tk}");
        match http::call("POST", url, Some(&body), &[("Content-Type", &ct), ("Authorization", &bearer), ("Accept", "application/json")], 20_000) {
            Err(e) => SubmitResult::Retryable(e.to_string()),
            Ok(r) if r.code == 401 || r.code == 403 => { *self.token.lock().unwrap() = None; SubmitResult::Retryable(format!("HTTP {}", r.code)) }
            Ok(r) if (200..300).contains(&r.code) && kind == "RFCE" => match dgii_status(&r.body) { // recepcionfc answers synchronously (no trackId)
                StatusResult::Rejected(m) => SubmitResult::Rejected(m),
                StatusResult::Accepted | StatusResult::AcceptedConditional => SubmitResult::received(format!("RFCE-{}", file_name.trim_end_matches(".xml"))),
                _ => SubmitResult::Retryable(format!("RFCE estado desconocido: {}", r.body.chars().take(200).collect::<String>())),
            },
            Ok(r) if (200..300).contains(&r.code) => json_field(&r.body, &["trackId"]).map(SubmitResult::received).unwrap_or(SubmitResult::Retryable("no trackId in response".into())),
            Ok(r) if r.code == 429 || r.code >= 500 => SubmitResult::Retryable(format!("HTTP {}", r.code)),
            Ok(r) => SubmitResult::Rejected(format!("HTTP {}: {}", r.code, r.body.chars().take(300).collect::<String>())),
        }
    }
    fn status(&self, track_id: &str) -> StatusResult {
        if self.ep.track_status.trim().is_empty() { return StatusResult::Pending; }
        let tk = match self.auth() { Ok(t) => t.unwrap_or_default(), Err(e) => return StatusResult::Error(e.to_string()) };
        let url = format!("{}{}trackid={}", self.ep.track_status, if self.ep.track_status.contains('?') { "&" } else { "?" }, super::xml::qr_url::enc(track_id));
        match http::call("GET", &url, None, &[("Authorization", &format!("Bearer {tk}"))], 20_000) {
            Ok(r) if r.code == 401 || r.code == 403 => { *self.token.lock().unwrap() = None; StatusResult::Pending }
            Ok(r) => dgii_status(&r.body),
            Err(e) => StatusResult::Error(e.to_string()),
        }
    }
    fn test_connection(&self) -> TestResult {
        let mut steps = vec![];
        let reach = http::call("GET", &self.ep.recepcion, None, &[], 10_000).ok().map(|r| r.code);
        steps.push(("reach_dgii".to_string(), reach.is_some()));
        let auth_ok = if self.ep.seed.trim().is_empty() || self.ep.validate_seed.trim().is_empty() { steps.push(("auth_urls_missing".into(), false)); false }
            else { let ok = matches!(self.auth(), Ok(Some(_))); steps.push(("auth".into(), ok)); ok };
        TestResult { ok: reach.is_some() && auth_ok, steps, detail: format!("HTTP={}", reach.map(|c| c.to_string()).unwrap_or("-".into())) }
    }
}

/// Certified-provider adapter. The generic contract is UNVERIFIED: each provider documents its own API.
pub struct GenericProviderTransport { base: String, key: String }
impl GenericProviderTransport { pub fn new(base: &str, key: &str) -> Self { GenericProviderTransport { base: base.into(), key: key.into() } } }
impl FiscalTransport for GenericProviderTransport {
    fn label(&self) -> &str { "Proveedor certificado (adaptador genérico, UNVERIFIED)" }
    fn submit(&self, _: &str, file_name: &str, xml: &str) -> SubmitResult {
        let auth = format!("Bearer {}", self.key);
        match http::call("POST", self.base.trim_end_matches('/'), Some(xml.as_bytes()), &[("Authorization", &auth), ("Content-Type", "application/xml"), ("Accept", "application/json"), ("X-File-Name", file_name)], 20_000) {
            Err(e) => SubmitResult::Retryable(e.to_string()),
            Ok(r) if (200..300).contains(&r.code) => SubmitResult::Received { track_id: json_field(&r.body, &["trackId", "id", "encf"]).unwrap_or_else(|| file_name.into()),
                security_code: json_field(&r.body, &["securityCode", "codigoSeguridad"]), qr: json_field(&r.body, &["qr", "url", "qrUrl"]) },
            Ok(r) if r.code == 401 || r.code == 403 => SubmitResult::NotConfigured(format!("API key rejected (HTTP {})", r.code)),
            Ok(r) if r.code == 429 || r.code >= 500 => SubmitResult::Retryable(format!("HTTP {}", r.code)),
            Ok(r) => SubmitResult::Rejected(format!("HTTP {}: {}", r.code, r.body.chars().take(300).collect::<String>())),
        }
    }
    fn status(&self, _: &str) -> StatusResult { StatusResult::Accepted }
    fn test_connection(&self) -> TestResult {
        let auth = format!("Bearer {}", self.key);
        let r = http::call("GET", &self.base, None, &[("Authorization", &auth)], 10_000).ok();
        let code = r.as_ref().map(|r| r.code);
        let ok = code.is_some_and(|c| (200..500).contains(&c) && c != 401 && c != 403);
        TestResult { ok, steps: vec![("reach_provider".into(), r.is_some()), ("api_key".into(), code.is_some_and(|c| c != 401 && c != 403))],
            detail: format!("HTTP={}", code.map(|c| c.to_string()).unwrap_or("-".into())) }
    }
}

/// Pure retry/backoff and state-transition rules (QueueEngine.kt).
pub mod engine {
    use super::{StatusResult, SubmitResult};
    use rand::Rng;
    pub const BASE_MS: i64 = 15_000;
    pub const CAP_MS: i64 = 30 * 60_000;
    pub const LEASE_MS: i64 = 2 * 60_000;
    pub const CONTINGENCY_WINDOW_MS: i64 = 72 * 3_600_000; // Decreto 587-24, Art. 40 (72 horas)
    pub const POLL_MS: [i64; 4] = [10_000, 30_000, 120_000, 900_000];
    /// Exponential backoff with full jitter.
    pub fn backoff_ms(attempts: i64, rnd: &mut impl Rng) -> i64 { let ceil = CAP_MS.min(BASE_MS << attempts.clamp(0, 20)); rnd.random_range(BASE_MS / 3..=ceil) }
    pub fn poll_delay_ms(polls: i64) -> i64 { POLL_MS[(polls.max(0) as usize).min(POLL_MS.len() - 1)] }
    #[derive(Clone, Debug, PartialEq)]
    pub struct Transition { pub state: &'static str, pub track_id: Option<String>, pub error: Option<String>, pub retry: bool }
    fn t(state: &'static str) -> Transition { Transition { state, track_id: None, error: None, retry: false } }
    pub fn after_submit(r: &SubmitResult) -> Transition {
        match r {
            SubmitResult::Received { track_id, .. } => Transition { track_id: Some(track_id.clone()), ..t("SUBMITTED") },
            SubmitResult::Rejected(m) => Transition { error: Some(m.clone()), ..t("REJECTED") },
            SubmitResult::Retryable(m) | SubmitResult::NotConfigured(m) => Transition { error: Some(m.clone()), retry: true, ..t("FAILED_RETRYABLE") },
        }
    }
    pub fn after_status(r: &StatusResult) -> Option<Transition> {
        match r {
            StatusResult::Accepted => Some(t("ACCEPTED")), StatusResult::AcceptedConditional => Some(t("ACCEPTED_CONDITIONAL")),
            StatusResult::Rejected(m) => Some(Transition { error: Some(m.clone()), ..t("REJECTED") }),
            StatusResult::Pending | StatusResult::Error(_) => None,
        }
    }
}

#[allow(dead_code)]
fn _assert_send() { fn s<T: Send>() {} s::<DgiiDirectTransport>(); let _ = Duration::ZERO; }
