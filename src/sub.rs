//! Suscripción (license per RNC at the relay). Line-by-line port of the Android `sub/SubCore.kt`, `SubStore.kt` and `SubClient.kt`.
//! `gate` is the ONLY place that decides locking, and only the new-sale path asks it. Data, reports, cuadre, devoluciones and
//! supplier e-CF reception never call it.
use crate::core::ids;
use crate::data::repos;
use anyhow::Result;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rusqlite::Connection;
use serde_json::{json, Map, Value};

pub const DAY: i64 = 86_400_000;
pub const HOUR: i64 = 3_600_000;
pub const RETRY_MS: i64 = 30 * 60_000;
pub const DEFAULT_BASE: &str = "https://cajitard-relay.cajitard.workers.dev";

/// Subscription view as the relay returns it (POST /sub/v1/status). All times are epoch ms.
#[derive(Clone, Debug, PartialEq)]
pub struct SubView {
    pub rnc: Option<String>, pub name: Option<String>,
    /// free | active | none | past_due | expired
    pub state: String,
    pub period_end: Option<i64>, pub grace_ends: Option<i64>, pub cancel_at_period_end: bool, pub interval: Option<String>,
    pub enforce: bool, pub payments_available: bool, pub can_manage: bool,
    pub grace_days: i64, pub offline_days: i64,
    pub monthly_cents: i64, pub annual_cents: i64, pub currency: String,
}
impl SubView {
    pub fn parse(json: &str) -> Option<SubView> {
        let m: Value = serde_json::from_str(json).ok()?;
        let o = m.as_object()?;
        let prices = o.get("prices").and_then(|p| p.as_object()).cloned().unwrap_or_default();
        let cents = |k: &str| prices.get(k).and_then(|p| p.get("amount_cents")).and_then(|v| v.as_i64()).unwrap_or(0);
        let s = |k: &str| o.get(k).and_then(|v| v.as_str()).map(String::from);
        let n = |k: &str| o.get(k).and_then(|v| v.as_i64());
        let b = |k: &str| o.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        Some(SubView { rnc: s("rnc"), name: s("name"), state: s("state")?, period_end: n("period_end"), grace_ends: n("grace_ends"),
            cancel_at_period_end: b("cancel_at_period_end"), interval: s("interval"), enforce: b("enforce"), payments_available: b("payments_available"),
            can_manage: b("can_manage"), grace_days: n("grace_days").unwrap_or(5), offline_days: n("offline_days").unwrap_or(7),
            monthly_cents: cents("monthly"), annual_cents: cents("annual"), currency: prices.get("currency").and_then(|v| v.as_str()).unwrap_or("dop").to_string() })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Reason { #[default] None, Unpaid, Offline }

/// What the sales screen must do right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Gate {
    pub blocked: bool,
    /// Red banner with a countdown (the 5-day unpaid grace).
    pub warn: bool,
    /// Unpaid vs "could not verify" (the 7-day offline tolerance): two separate rules, two separate messages.
    pub reason: Reason,
    pub remaining_ms: i64,
}

pub fn access(v: &SubView, now: i64) -> &'static str {
    if v.state == "free" { "ok" }
    else if v.state == "active" && v.period_end.is_some_and(|p| now < p) { "ok" }
    else if v.grace_ends.is_some_and(|g| now < g) { "warn" }
    else { "blocked" }
}

/// Never checked, or enforcement OFF at the relay -> open. `max_seen_ms` is the latest clock reading ever stored,
/// so setting the clock back does not extend any grace.
pub fn gate(v: Option<&SubView>, last_ok_ms: Option<i64>, max_seen_ms: i64, now_raw: i64) -> Gate {
    let (Some(v), Some(last_ok)) = (v, last_ok_ms) else { return Gate::default() };
    if !v.enforce { return Gate::default(); }
    let now = now_raw.max(max_seen_ms);
    let a = access(v, now);
    if a == "blocked" { return Gate { blocked: true, reason: Reason::Unpaid, ..Gate::default() }; }
    if v.state != "free" && now - last_ok > v.offline_days * DAY { return Gate { blocked: true, reason: Reason::Offline, ..Gate::default() }; }
    if a == "warn" { return Gate { warn: true, reason: Reason::Unpaid, remaining_ms: (v.grace_ends.unwrap_or(0) - now).max(0), ..Gate::default() }; }
    Gate::default()
}

/// Whole days left for the big "5 DÍAS" counter (rounded up, 0 when blocked).
pub fn days_left(ms: i64) -> i64 { if ms <= 0 { 0 } else { (ms + DAY - 1) / DAY } }

// ---------------------------------------------------------------- store (app_settings)
#[derive(Clone, Debug, Default)]
pub struct Snap { pub view: Option<SubView>, pub last_ok_ms: Option<i64>, pub max_seen_ms: i64, pub last_try_ms: Option<i64> }
impl Snap {
    pub fn gate(&self, now: i64) -> Gate { gate(self.view.as_ref(), self.last_ok_ms, self.max_seen_ms, now) }
}
pub fn load(c: &Connection) -> Snap {
    let n = |k: &str| repos::setting(c, k).and_then(|s| s.parse::<i64>().ok());
    Snap { view: repos::setting(c, "sub.view").and_then(|j| SubView::parse(&j)), last_ok_ms: n("sub.lastOk"), max_seen_ms: n("sub.maxSeen").unwrap_or(0), last_try_ms: n("sub.lastTry") }
}
pub fn save_ok(c: &Connection, json: &str, now: i64) {
    let _ = repos::set_setting(c, "sub.view", Some(json)); let _ = repos::set_setting(c, "sub.lastOk", Some(&now.to_string()));
    let _ = repos::set_setting(c, "sub.lastTry", Some(&now.to_string())); touch(c, now);
}
pub fn save_try(c: &Connection, now: i64) { let _ = repos::set_setting(c, "sub.lastTry", Some(&now.to_string())); touch(c, now); }
pub fn touch(c: &Connection, now: i64) {
    let m = repos::setting(c, "sub.maxSeen").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    if now > m { let _ = repos::set_setting(c, "sub.maxSeen", Some(&now.to_string())); }
}
/// RNC/name typed by the owner when the DGII setup has none yet.
pub fn manual_rnc(c: &Connection) -> (Option<String>, Option<String>) { (repos::setting(c, "sub.rnc"), repos::setting(c, "sub.name")) }
pub fn save_manual(c: &Connection, rnc: &str, name: &str) { let _ = repos::set_setting(c, "sub.rnc", Some(rnc)); let _ = repos::set_setting(c, "sub.name", Some(name)); }
/// RNC of the DGII setup (business profile), or None. The subscription must use this one.
pub fn dgii_rnc(c: &Connection) -> Option<String> { repos::business(c).map(|b| b.rnc).filter(|r| !r.is_empty()) }
/// RNC + name of this business: the DGII setup, else what the owner typed.
pub fn identity(c: &Connection) -> (Option<String>, Option<String>) {
    match repos::business(c) { Some(b) if !b.rnc.is_empty() => (Some(b.rnc), Some(b.trade_name.filter(|t| !t.is_empty()).unwrap_or(b.legal_name))), _ => manual_rnc(c) }
}
/// Daily; after a failure retry every 30 min; clock moved back.
pub fn needs_check(now: i64, s: &Snap, force: bool) -> bool {
    force || s.last_try_ms.is_none() || s.last_ok_ms.is_none()
        || (now - s.last_ok_ms.unwrap() > DAY && now - s.last_try_ms.unwrap() > RETRY_MS) || now < s.last_ok_ms.unwrap()
}
pub fn valid_rnc(r: &str) -> bool { (r.len() == 9 || r.len() == 11) && r.bytes().all(|b| b.is_ascii_digit()) }

// ---------------------------------------------------------------- client
/// What the app can use to prove it owns an RNC. No login: the relay token of a paired device, or the business's own DGII certificate.
pub trait SubProof {
    /// Relay device token, only if it belongs to `rnc`.
    fn token(&self, rnc: &str) -> Option<String>;
    fn cert_der_b64(&self) -> Option<String>;
    /// SHA256withRSA over `msg` with the certificate's private key (stays in the OS keychain).
    fn sign(&self, msg: &[u8]) -> Option<Vec<u8>>;
}
#[derive(Debug, Clone, PartialEq)]
pub struct SubError { pub code: String, pub http: u16 }
impl std::fmt::Display for SubError { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "{}", self.code) } }
impl std::error::Error for SubError {}
fn err(code: &str) -> SubError { SubError { code: code.into(), http: 0 } }

pub type Http<'a> = &'a dyn Fn(&str, &str, Option<&str>, Option<&str>) -> Result<String>;

/// Real network (ureq, via the relay client's `http`).
pub fn net_http(m: &str, u: &str, b: Option<&str>, t: Option<&str>) -> Result<String> { crate::ecf::relay::http(m, u, b, t) }

pub struct SubClient<'a> { pub base: String, pub proof: &'a dyn SubProof, pub http: Http<'a> }
impl SubClient<'_> {
    fn send(&self, m: &str, url: &str, body: Option<&str>, token: Option<&str>) -> Result<String, SubError> {
        (self.http)(m, url, body, token).map_err(|e| match e.downcast_ref::<crate::ecf::relay::HttpError>() {
            Some(h) => {
                let code = serde_json::from_str::<Value>(&h.body).ok().and_then(|v| v.get("error").and_then(|c| c.as_str()).map(String::from)).unwrap_or_else(|| format!("http_{}", h.code));
                SubError { code, http: h.code }
            }
            None => err("sin_red"),
        })
    }
    fn parse(s: &str) -> Result<Map<String, Value>, SubError> { serde_json::from_str::<Value>(s).ok().and_then(|v| v.as_object().cloned()).ok_or_else(|| err("respuesta")) }
    fn call_text(&self, action: &str, rnc: &str, name: Option<&str>, extra: &[(&str, Value)]) -> Result<String, SubError> {
        let base = self.base.trim_end_matches('/');
        let mut body = Map::new();
        body.insert("rnc".into(), json!(rnc)); body.insert("name".into(), json!(name));
        for (k, v) in extra { body.insert((*k).into(), v.clone()); }
        let tok = self.proof.token(rnc);
        if tok.is_none() {
            let der = self.proof.cert_der_b64().ok_or_else(|| err("sin_certificado"))?;
            let ch = Self::parse(&self.send("POST", &format!("{base}/sub/v1/challenge"), Some(&json!({"rnc": rnc}).to_string()), None)?)?
                .get("challenge").and_then(|c| c.as_str()).map(String::from).ok_or_else(|| err("reto"))?;
            let sig = self.proof.sign(format!("cajitard-sub|{ch}|{action}").as_bytes()).ok_or_else(|| err("sin_certificado"))?;
            body.insert("challenge".into(), json!(ch)); body.insert("cert".into(), json!(der)); body.insert("sig".into(), json!(B64.encode(sig)));
        }
        self.send("POST", &format!("{base}/sub/v1/{action}"), Some(&Value::Object(body).to_string()), tok.as_deref())
    }
    /// Raw JSON is kept so the app can cache exactly what the relay said.
    pub fn status_json(&self, rnc: &str, name: Option<&str>) -> Result<String, SubError> { self.call_text("status", rnc, name, &[]) }
    pub fn redeem_json(&self, rnc: &str, name: Option<&str>, code: &str) -> Result<String, SubError> { self.call_text("redeem", rnc, name, &[("code", json!(code))]) }
    pub fn checkout_url(&self, rnc: &str, name: Option<&str>, annual: bool) -> Result<String, SubError> {
        let t = self.call_text("checkout", rnc, name, &[("interval", json!(if annual { "annual" } else { "monthly" }))])?;
        Self::parse(&t)?.get("url").and_then(|u| u.as_str()).map(String::from).ok_or_else(|| err("respuesta"))
    }
    /// "Mis facturas": one row per paid charge (raw JSON, parsed by `parse_invoices`).
    pub fn invoices_json(&self, rnc: &str, name: Option<&str>) -> Result<String, SubError> { self.call_text("invoices", rnc, name, &[]) }
    /// The PDF "Comprobante de pago" of one charge, as bytes (the relay answers JSON+base64 because the HTTP layer reads text).
    pub fn invoice_pdf(&self, rnc: &str, name: Option<&str>, id: &str) -> Result<(String, Vec<u8>), SubError> {
        let t = self.call_text("invoice-pdf", rnc, name, &[("id", json!(id)), ("encoding", json!("base64"))])?;
        let m = Self::parse(&t)?;
        let bytes = m.get("pdf_base64").and_then(|v| v.as_str()).and_then(|b| B64.decode(b).ok()).filter(|b| b.starts_with(b"%PDF")).ok_or_else(|| err("respuesta"))?;
        let name = m.get("filename").and_then(|v| v.as_str()).map(sane_filename).unwrap_or_else(|| "comprobante.pdf".into());
        Ok((name, bytes))
    }
    pub fn portal_url(&self, rnc: &str, name: Option<&str>) -> Result<String, SubError> {
        let t = self.call_text("portal", rnc, name, &[])?;
        Self::parse(&t)?.get("url").and_then(|u| u.as_str()).map(String::from).ok_or_else(|| err("respuesta"))
    }
}

/// I18n key of the friendly message for an error (same mapping as the Android `subErrKey`).
/// One paid charge, as listed by the relay. Times are epoch ms, money in cents (ITBIS 18% included).
#[derive(Clone, Debug, PartialEq)]
pub struct InvRow { pub id: String, pub number: String, pub paid_at: i64, pub period_start: i64, pub period_end: i64, pub amount_cents: i64, pub itbis_cents: i64 }
/// Newest first. Rows without an id or a positive amount are dropped.
pub fn parse_invoices(json: &str) -> Option<Vec<InvRow>> {
    let m: Value = serde_json::from_str(json).ok()?;
    let mut v: Vec<InvRow> = m.get("invoices")?.as_array()?.iter().filter_map(|o| {
        let n = |k: &str| o.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
        let id = o.get("id")?.as_str()?.to_string(); let amount = n("amount_cents");
        if id.is_empty() || amount <= 0 { return None; }
        Some(InvRow { id, number: o.get("number").and_then(|x| x.as_str()).unwrap_or("").to_string(), paid_at: n("paid_at"), period_start: n("period_start"), period_end: n("period_end"), amount_cents: amount, itbis_cents: n("itbis_cents") })
    }).collect();
    v.sort_by(|a, b| b.paid_at.cmp(&a.paid_at)); Some(v)
}
/// A file name that is safe to offer in a save dialog (no paths, only letters, digits, dash, dot).
pub fn sane_filename(n: &str) -> String {
    let s: String = n.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect();
    let s = s.trim_matches('.').to_string(); if s.is_empty() { "comprobante.pdf".into() } else if s.ends_with(".pdf") { s } else { format!("{s}.pdf") }
}

pub fn err_key(e: &SubError) -> &'static str {
    match e.code.as_str() {
        "sin_certificado" => "sub_err_cert", "certificado_distinto" => "sub_err_cert_other", "pagos_no_disponibles" => "sub_soon",
        "codigo_invalido" => "sub_err_code", "demasiados_intentos" => "sub_err_many", "gratis" => "sub_err_gratis", "ya_activa" => "sub_err_active",
        "sin_suscripcion" => "sub_err_nomanage", "rnc" => "sub_err_rnc",
        _ => if e.http == 0 { "sub_err_offline" } else { "sub_err_generic" },
    }
}

/// Only https (or loopback for tests) URLs are ever opened in the browser.
pub fn url_ok(u: &str) -> bool { u.starts_with("https://") || u.starts_with("http://127.0.0.1") }

/// One status check against the relay; updates the store and returns the error key if it failed.
pub fn check(c: &Connection, client: &SubClient, force: bool) -> Option<&'static str> {
    let now = ids::now_ms(); let snap = load(c); touch(c, now);
    if !needs_check(now, &snap, force) { return None; }
    let (Some(rnc), name) = identity(c) else { return None };
    match client.status_json(&rnc, name.as_deref()) {
        Ok(j) if SubView::parse(&j).is_some() => { save_ok(c, &j, ids::now_ms()); None }
        Ok(_) => { save_try(c, ids::now_ms()); Some("sub_err_generic") }
        Err(e) => { save_try(c, ids::now_ms()); Some(err_key(&e)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn v(state: &str, period_end: Option<i64>, grace_ends: Option<i64>, enforce: bool) -> SubView {
        SubView { rnc: Some("131234567".into()), name: Some("Colmado".into()), state: state.into(), period_end, grace_ends, cancel_at_period_end: false, interval: None,
            enforce, payments_available: true, can_manage: false, grace_days: 5, offline_days: 7, monthly_cents: 100000, annual_cents: 1000000, currency: "dop".into() }
    }
    const T0: i64 = 1_800_000_000_000;

    #[test] fn open_when_never_checked_or_enforcement_off() {
        assert_eq!(gate(None, None, 0, T0), Gate::default());
        assert_eq!(gate(Some(&v("none", None, None, true)), None, 0, T0), Gate::default());
        assert_eq!(gate(Some(&v("expired", None, None, false)), Some(T0), 0, T0), Gate::default());
    }
    #[test] fn free_and_paid_are_open() {
        assert_eq!(gate(Some(&v("free", None, None, true)), Some(T0), 0, T0), Gate::default());
        assert_eq!(gate(Some(&v("active", Some(T0 + DAY), None, true)), Some(T0), 0, T0), Gate::default());
    }
    #[test] fn free_never_needs_to_be_online() { assert!(!gate(Some(&v("free", None, None, true)), Some(T0 - 400 * DAY), 0, T0).blocked); }
    #[test] fn grace_counts_five_to_zero_days_then_blocks_new_sales() {
        let end = T0;
        let view = v("past_due", Some(end - 5 * DAY), Some(end), true);
        for (d, shown) in [(5, 5), (4, 4), (3, 3), (2, 2), (1, 1)] {
            let now = end - d * DAY + 1000; // just inside day d
            let g = gate(Some(&view), Some(now), 0, now);
            assert!(g.warn && !g.blocked && g.reason == Reason::Unpaid, "day {d}");
            assert_eq!(days_left(g.remaining_ms), shown, "day {d}");
        }
        let g = gate(Some(&view), Some(end - 1), 0, end - 1000); assert!(g.warn);
        let g = gate(Some(&view), Some(end), 0, end); assert!(g.blocked && g.reason == Reason::Unpaid);
        assert_eq!(days_left(g.remaining_ms), 0);
    }
    #[test] fn unpaid_and_offline_are_separate_rules() {
        // paid, but no successful check for 8 days -> OFFLINE block (own reason)
        let view = v("active", Some(T0 + 30 * DAY), None, true);
        let g = gate(Some(&view), Some(T0 - 8 * DAY), 0, T0); assert!(g.blocked && g.reason == Reason::Offline);
        // 6 days offline is still tolerated
        assert!(!gate(Some(&view), Some(T0 - 6 * DAY), 0, T0).blocked);
        // unpaid inside grace but 6 days since last check: grace banner still shows (offline tolerance not exceeded)
        let un = v("past_due", Some(T0 - DAY), Some(T0 + 4 * DAY), true);
        let g = gate(Some(&un), Some(T0 - 6 * DAY), 0, T0); assert!(g.warn && !g.blocked);
        // unpaid in grace AND offline > 7 days -> offline block
        let g = gate(Some(&un), Some(T0 - 8 * DAY), 0, T0); assert!(g.blocked && g.reason == Reason::Offline);
    }
    #[test] fn clock_set_back_does_not_extend_grace() {
        let view = v("past_due", Some(T0 - 5 * DAY), Some(T0), true);
        let g = gate(Some(&view), Some(T0 - 1000), T0 + DAY, T0 - 3 * DAY); // clock rewound 4 days, but we saw T0+1d
        assert!(g.blocked);
    }
    #[test] fn view_parses_the_relay_json() {
        let j = r#"{"rnc":"131234567","name":"Colmado","state":"past_due","period_end":1,"grace_ends":2,"cancel_at_period_end":true,"interval":"monthly","enforce":true,
            "payments_available":false,"can_manage":true,"grace_days":5,"offline_days":7,"prices":{"monthly":{"amount_cents":100000},"annual":{"amount_cents":1000000},"currency":"dop"}}"#;
        let p = SubView::parse(j).unwrap();
        assert_eq!((p.state.as_str(), p.period_end, p.grace_ends, p.monthly_cents, p.annual_cents), ("past_due", Some(1), Some(2), 100000, 1000000));
        assert!(p.enforce && p.can_manage && p.cancel_at_period_end && !p.payments_available);
        assert!(SubView::parse("nope").is_none() && SubView::parse("{}").is_none());
    }
    #[test] fn store_roundtrip_and_clock_guard() {
        let c = crate::data::db::open_memory().unwrap();
        assert!(load(&c).view.is_none());
        let j = r#"{"state":"free"}"#; save_ok(&c, j, 1000);
        let s = load(&c); assert_eq!((s.last_ok_ms, s.max_seen_ms, s.last_try_ms), (Some(1000), 1000, Some(1000)));
        touch(&c, 500); assert_eq!(load(&c).max_seen_ms, 1000);
        touch(&c, 2000); assert_eq!(load(&c).max_seen_ms, 2000);
        assert!(!needs_check(1000 + 1000, &s, false)); assert!(needs_check(1000 + DAY + RETRY_MS + 1, &s, false)); assert!(needs_check(1, &s, false)); assert!(needs_check(2000, &s, true));
        save_manual(&c, "131234567", "Colmado"); assert_eq!(identity(&c), (Some("131234567".into()), Some("Colmado".into())));
    }
    #[test] fn rnc_validation() { assert!(valid_rnc("131234567") && valid_rnc("00112345678") && !valid_rnc("1234") && !valid_rnc("13123456x")); }

    // ---- client with a real RSA signature check and a fake network
    struct Proof { key: rsa::RsaPrivateKey, token: Option<String> }
    impl SubProof for Proof {
        fn token(&self, rnc: &str) -> Option<String> { self.token.clone().filter(|t| t.starts_with(&format!("{rnc}."))) }
        fn cert_der_b64(&self) -> Option<String> { Some(B64.encode(b"der")) }
        fn sign(&self, msg: &[u8]) -> Option<Vec<u8>> {
            use rsa::signature::{SignatureEncoding, Signer};
            Some(rsa::pkcs1v15::SigningKey::<sha2::Sha256>::new(self.key.clone()).sign(msg).to_vec())
        }
    }
    #[test] fn client_signs_the_challenge_and_maps_errors() {
        use rsa::signature::Verifier;
        let key = rsa::RsaPrivateKey::new(&mut rand_core_compat(), 1024).unwrap();
        let pubk = rsa::pkcs1v15::VerifyingKey::<sha2::Sha256>::new(key.to_public_key());
        let proof = Proof { key, token: None };
        let seen = std::cell::RefCell::new(Vec::<(String, String)>::new());
        let http = |_m: &str, u: &str, b: Option<&str>, _t: Option<&str>| -> Result<String> {
            seen.borrow_mut().push((u.to_string(), b.unwrap_or("").to_string()));
            if u.ends_with("/challenge") { return Ok(r#"{"challenge":"131234567.1.abc.def"}"#.into()); }
            if u.ends_with("/redeem") { return Err(crate::ecf::relay::HttpError { code: 403, body: r#"{"error":"codigo_invalido"}"#.into() }.into()); }
            Ok(r#"{"url":"https://pay.example/x"}"#.into())
        };
        let cl = SubClient { base: "https://r.example/".into(), proof: &proof, http: &http };
        assert_eq!(cl.checkout_url("131234567", Some("Colmado"), true).unwrap(), "https://pay.example/x");
        let calls = seen.borrow().clone();
        let body: Value = serde_json::from_str(&calls[1].1).unwrap();
        assert_eq!(body["interval"], "annual"); assert_eq!(body["challenge"], "131234567.1.abc.def");
        let sig = rsa::pkcs1v15::Signature::try_from(B64.decode(body["sig"].as_str().unwrap()).unwrap().as_slice()).unwrap();
        pubk.verify(b"cajitard-sub|131234567.1.abc.def|checkout", &sig).expect("signature over cajitard-sub|challenge|action");
        let e = cl.redeem_json("131234567", None, "x").unwrap_err();
        assert_eq!((e.code.as_str(), e.http, err_key(&e)), ("codigo_invalido", 403, "sub_err_code"));
        let off = |_: &str, _: &str, _: Option<&str>, _: Option<&str>| -> Result<String> { Err(anyhow::anyhow!("dns")) };
        let cl2 = SubClient { base: "https://r.example".into(), proof: &proof, http: &off };
        assert_eq!(err_key(&cl2.checkout_url("131234567", None, false).unwrap_err()), "sub_err_offline");
        // with a relay token for THIS rnc no signature is needed
        let p2 = Proof { key: proof.key.clone(), token: Some("131234567.tok".into()) };
        seen.borrow_mut().clear();
        let cl3 = SubClient { base: "https://r.example".into(), proof: &p2, http: &http };
        cl3.portal_url("131234567", None).unwrap(); assert_eq!(seen.borrow().len(), 1);
        // a token of ANOTHER rnc is not used
        seen.borrow_mut().clear(); cl3.portal_url("999999999", None).unwrap(); assert_eq!(seen.borrow().len(), 2);
    }
    fn rand_core_compat() -> impl rsa::rand_core::CryptoRngCore { rsa::rand_core::OsRng }
    #[test] fn only_https_urls_open() { assert!(url_ok("https://x.y") && !url_ok("http://evil.com") && !url_ok("javascript:alert(1)")); }
    #[test] fn invoices_parse_sort_and_pdf_download() {
        let j = r#"{"invoices":[{"id":"hp:a","number":"CP-000001","paid_at":10,"period_start":10,"period_end":20,"amount_cents":100000,"itbis_cents":15254},
            {"id":"hp:b","number":"CP-000002","paid_at":30,"period_start":30,"period_end":40,"amount_cents":100000,"itbis_cents":15254},{"id":"","amount_cents":5},{"id":"hp:z","amount_cents":0}]}"#;
        let r = parse_invoices(j).unwrap(); assert_eq!(r.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["hp:b", "hp:a"]); assert_eq!((r[0].amount_cents, r[0].itbis_cents), (100000, 15254));
        assert!(parse_invoices("nope").is_none() && parse_invoices("{}").is_none() && parse_invoices(r#"{"invoices":[]}"#).unwrap().is_empty());
        let key = rsa::RsaPrivateKey::new(&mut rand_core_compat(), 1024).unwrap();
        let proof = Proof { key, token: Some("131234567.tok".into()) };
        let seen = std::cell::RefCell::new(Vec::<(String, String)>::new());
        let http = |_m: &str, u: &str, b: Option<&str>, _t: Option<&str>| -> Result<String> {
            seen.borrow_mut().push((u.to_string(), b.unwrap_or("").to_string()));
            if u.ends_with("/invoices") { return Ok(j.into()); }
            if b.is_some_and(|b| b.contains("hp:bad")) { return Ok(format!(r#"{{"filename":"x.pdf","pdf_base64":"{}"}}"#, B64.encode(b"<html>not a pdf"))); }
            Ok(format!(r#"{{"filename":"../../etc/comprobante CP-000002.pdf","pdf_base64":"{}"}}"#, B64.encode(b"%PDF-1.4\n%%EOF")))
        };
        let cl = SubClient { base: "https://r.example".into(), proof: &proof, http: &http };
        assert_eq!(parse_invoices(&cl.invoices_json("131234567", None).unwrap()).unwrap().len(), 2);
        let (name, bytes) = cl.invoice_pdf("131234567", Some("Colmado"), "hp:b").unwrap();
        assert!(bytes.starts_with(b"%PDF")); assert!(!name.contains('/') && name.ends_with(".pdf"), "{name}");
        let body: Value = serde_json::from_str(&seen.borrow().last().unwrap().1).unwrap(); assert_eq!((body["id"].as_str(), body["encoding"].as_str()), (Some("hp:b"), Some("base64")));
        assert_eq!(cl.invoice_pdf("131234567", None, "hp:bad").unwrap_err().code, "respuesta", "a non-PDF answer is never saved");
        assert_eq!(sane_filename("a b/c.pdf"), "a_b_c.pdf");
    }
}
