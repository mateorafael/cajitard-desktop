//! CajitaRD Relay client + received documents, ported 1:1 from `relay/RelayClient.kt`, `relay/Received.kt`.
//! One outbound WebSocket while the app is open; the relay pushes documents. The .p12 never leaves this computer:
//! only the signed ARECF goes back.
use super::sign::{verify, XmlSigner};
use crate::core::{ids, money};
use crate::data::rows::{one, query, scalar, Row};
use anyhow::{anyhow, bail, Result};
use chrono::{Datelike, FixedOffset, TimeZone};
use rusqlite::{params, Connection, ToSql};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};

pub fn sha256_hex(s: &str) -> String { Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect() }
/// 10 years from receipt (Art. 50 Código Tributario per DGII FAQ).
pub fn keep_until(now_ms: i64) -> String {
    let d = chrono::Utc.timestamp_millis_opt(now_ms).unwrap();
    let k = d.with_year(d.year() + 10).unwrap_or_else(|| d + chrono::Duration::days(3653));
    ids::iso_of(k.timestamp_millis())
}

// ---------------- received store (append-only, SQL triggers) ----------------
pub mod received {
    use super::*;
    pub fn list(c: &Connection, limit: i64) -> Vec<Row> { query(c, "SELECT * FROM received_ecf ORDER BY received_at DESC LIMIT ?", [limit]).unwrap_or_default() }
    pub fn latest_for(c: &Connection, rnc: Option<&str>, encf: Option<&str>) -> Option<Row> {
        one(c, "SELECT * FROM received_ecf WHERE rnc_emisor IS ? AND encf IS ? ORDER BY received_at DESC LIMIT 1", params![rnc, encf]).ok().flatten()
    }
    pub fn accepted_for(c: &Connection, rnc: Option<&str>, encf: Option<&str>) -> Option<Row> {
        one(c, "SELECT * FROM received_ecf WHERE rnc_emisor IS ? AND encf IS ? AND estado=0 ORDER BY received_at LIMIT 1", params![rnc, encf]).ok().flatten()
    }
    pub fn count_acecf(c: &Connection) -> i64 { scalar(c, "SELECT COUNT(*) FROM received_acecf", []).unwrap_or(0) }
}

/// First occurrence of each wanted element (no DTDs). "_root" = document element local name. Empty map if not XML.
pub fn fields(xml: &str) -> HashMap<String, String> {
    const WANTED: [&str; 10] = ["Version", "TipoeCF", "eNCF", "RNCEmisor", "RazonSocialEmisor", "FechaEmision", "MontoTotal", "TotalITBIS", "RNCComprador", "Estado"];
    let mut out = HashMap::new();
    if xml.to_ascii_lowercase().contains("<!doctype") { return out; }
    let Ok(doc) = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')) else { return out };
    out.insert("_root".into(), doc.root_element().tag_name().name().to_string());
    for n in doc.descendants().filter(|n| n.is_element()) {
        let k = n.tag_name().name();
        if WANTED.contains(&k) && !out.contains_key(k) {
            out.insert(k.into(), n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect::<String>().trim().to_string());
        }
    }
    out
}
fn esc(s: Option<&str>) -> String { s.unwrap_or("").replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

#[derive(Clone, Debug)]
pub struct Ack { pub arecf: String, pub estado: i64, pub motivo: Option<i64> }

/// Validates an incoming e-CF, stores it and builds + signs the ARECF.
/// CodigoMotivoNoRecibido: 1 especificación, 2 firma, 3 duplicado, 4 RNC comprador no corresponde ("ARECF v1.0.xsd").
pub fn on_ecf(c: &mut Connection, my_rnc: Option<&str>, signer: &dyn XmlSigner, env: &str, xml: &str, late: bool, now_ms: i64) -> Result<Ack> {
    let tx = c.transaction()?;
    let sha = sha256_hex(xml);
    let f = fields(xml);
    let g = |k: &str| f.get(k).cloned();
    let (rnc_emisor, encf) = (g("RNCEmisor"), g("eNCF"));
    if let Some(r) = received::latest_for(&tx, rnc_emisor.as_deref(), encf.as_deref()).filter(|r| r.str("sha256").as_deref() == Some(sha.as_str()) && r.str("arecf_xml").is_some()) {
        return Ok(Ack { arecf: r.s("arecf_xml"), estado: r.l("estado"), motivo: r.long("motivo") }); // same document again: same answer
    }
    let blank = |k: &str| f.get(k).map_or(true, |v| v.trim().is_empty());
    let motivo = if f.get("_root").map(String::as_str) != Some("ECF") || ["Version", "TipoeCF", "eNCF", "RNCEmisor", "RazonSocialEmisor", "FechaEmision", "MontoTotal"].iter().any(|k| blank(k)) { Some(1) }
        else if !verify(xml, now_ms).ok { Some(2) }
        else if received::accepted_for(&tx, rnc_emisor.as_deref(), encf.as_deref()).is_some() { Some(3) }
        else if g("RNCComprador").as_deref() != my_rnc { Some(4) } else { None };
    let estado = if motivo.is_none() { 0 } else { 1 };
    let at = FixedOffset::west_opt(4 * 3600).unwrap().timestamp_millis_opt(now_ms).unwrap().format("%d-%m-%Y %H:%M:%S");
    let mut canonical = format!("<ARECF><DetalleAcusedeRecibo><Version>1.0</Version><RNCEmisor>{}</RNCEmisor><RNCComprador>{}</RNCComprador><eNCF>{}</eNCF><Estado>{estado}</Estado>",
        esc(rnc_emisor.as_deref()), esc(g("RNCComprador").as_deref().or(my_rnc)), esc(encf.as_deref()));
    if let Some(m) = motivo { canonical.push_str(&format!("<CodigoMotivoNoRecibido>{m}</CodigoMotivoNoRecibido>")); }
    canonical.push_str(&format!("<FechaHoraAcuseRecibo>{at}</FechaHoraAcuseRecibo></DetalleAcusedeRecibo></ARECF>"));
    let arecf = signer.sign(&canonical, "ARECF")?.xml;
    let vals: Vec<(&str, Box<dyn ToSql>)> = vec![
        ("id", Box::new(ids::uuid_v7())), ("env", Box::new(env.to_string())), ("rnc_emisor", Box::new(rnc_emisor.clone())), ("razon_social_emisor", Box::new(g("RazonSocialEmisor"))),
        ("rnc_comprador", Box::new(g("RNCComprador"))), ("encf", Box::new(encf.clone())), ("tipo", Box::new(g("TipoeCF").and_then(|v| v.parse::<i64>().ok()))),
        ("fecha_emision", Box::new(g("FechaEmision"))), ("monto_total_minor", Box::new(g("MontoTotal").and_then(|v| money::parse_minor(&v)))),
        ("itbis_minor", Box::new(g("TotalITBIS").and_then(|v| money::parse_minor(&v)))), ("xml", Box::new(xml.to_string())), ("sha256", Box::new(sha)),
        ("estado", Box::new(estado)), ("motivo", Box::new(motivo)), ("arecf_xml", Box::new(arecf.clone())), ("late", Box::new(late as i64)),
        ("received_at", Box::new(ids::iso_of(now_ms))), ("keep_until", Box::new(keep_until(now_ms)))];
    let cols: Vec<&str> = vals.iter().map(|v| v.0).collect();
    let sql = format!("INSERT INTO received_ecf({}) VALUES({})", cols.join(","), vec!["?"; cols.len()].join(","));
    tx.execute(&sql, rusqlite::params_from_iter(vals.iter().map(|v| &v.1)))?;
    tx.commit()?;
    Ok(Ack { arecf, estado, motivo })
}

pub fn on_acecf(c: &Connection, env: &str, xml: &str, now_ms: i64) -> Result<()> {
    let f = fields(xml);
    c.execute("INSERT INTO received_acecf(id,env,rnc_comprador,encf,estado,xml,sha256,received_at,keep_until) VALUES(?,?,?,?,?,?,?,?,?)",
        params![ids::uuid_v7(), env, f.get("RNCComprador"), f.get("eNCF"), f.get("Estado"), xml, sha256_hex(xml), ids::iso_of(now_ms), keep_until(now_ms)])?;
    Ok(())
}

// ---------------- relay client ----------------
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayState { Connecting, Online, Offline, Unauthorized }
#[derive(Clone, Debug, PartialEq)]
pub struct Urls { pub recepcion: String, pub aprobacion_comercial: String, pub autenticacion: String }
#[derive(Clone, Debug)]
pub struct Pairing { pub token: String, pub rnc: String, pub name: String, pub urls: BTreeMap<String, Urls> }
#[derive(Debug)]
pub struct HttpError { pub code: u16, pub body: String }
impl std::fmt::Display for HttpError { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "HTTP {}: {}", self.code, self.body.chars().take(200).collect::<String>()) } }
impl std::error::Error for HttpError {}

/// Handles one server message. Returns the messages to send back (reply / ack). Pure: unit-testable without network.
pub fn handle(c: &mut Connection, my_rnc: Option<&str>, signer: &dyn XmlSigner, msg: &str, now_ms: i64) -> Vec<String> {
    let Ok(m) = serde_json::from_str::<Value>(msg) else { return vec![] };
    if m["type"] != "jobs" { return vec![]; }
    let Some(jobs) = m["jobs"].as_array() else { return vec![] };
    let (mut out, mut acks) = (vec![], vec![]);
    for j in jobs {
        let (Some(id), Some(xml)) = (j["id"].as_str(), j["xml"].as_str()) else { continue };
        let env = j["env"].as_str().unwrap_or("testecf");
        let late = j["late"].as_i64() == Some(1);
        match j["kind"].as_str() {
            Some("ecf") => if let Ok(a) = on_ecf(c, my_rnc, signer, env, xml, late, now_ms) { out.push(json!({"type": "reply", "id": id, "arecf": a.arecf}).to_string()) }, // stored before answering
            Some("acecf") => if on_acecf(c, env, xml, now_ms).is_ok() { acks.push(id.to_string()) },
            _ => {}
        }
    }
    if !acks.is_empty() { out.push(json!({"type": "ack", "ids": acks}).to_string()); }
    out
}

/// Only https (or http to localhost for local testing).
pub fn allowed_url(u: &str) -> bool {
    u.starts_with("https://") || regex::Regex::new(r"^http://(localhost|127\.0\.0\.1|10\.0\.2\.2)(:\d+)?(/.*)?$").unwrap().is_match(u)
}
pub fn ws_url(http_base: &str) -> String { if let Some(r) = http_base.strip_prefix("http") { format!("ws{r}") } else { http_base.into() } }

pub fn parse_urls(v: &Value) -> BTreeMap<String, Urls> {
    let s = |x: &Value| x.as_str().map(String::from).unwrap_or_else(|| x.to_string());
    v.as_object().map(|o| o.iter().map(|(k, u)| (k.clone(), Urls { recepcion: s(&u["recepcion"]), aprobacion_comercial: s(&u["aprobacionComercial"]), autenticacion: s(&u["autenticacion"]) })).collect()).unwrap_or_default()
}
pub fn urls_to_json(u: &BTreeMap<String, Urls>) -> String {
    Value::Object(u.iter().map(|(k, x)| (k.clone(), json!({"recepcion": x.recepcion, "aprobacionComercial": x.aprobacion_comercial, "autenticacion": x.autenticacion}))).collect()).to_string()
}

pub fn http(method: &str, url: &str, body: Option<&str>, token: Option<&str>) -> Result<String> {
    if !allowed_url(url) { bail!("relay URL must be https"); }
    let agent = ureq::AgentBuilder::new().timeout_connect(std::time::Duration::from_secs(10)).timeout(std::time::Duration::from_secs(20)).build();
    let mut r = agent.request(method, url).set("accept", "application/json");
    if let Some(t) = token { r = r.set("authorization", &format!("Bearer {t}")); }
    let res = match body { Some(b) => r.set("content-type", "application/json; charset=utf-8").send_string(b), None => r.call() };
    match res {
        Ok(r) => Ok(r.into_string()?),
        Err(ureq::Error::Status(code, r)) => Err(HttpError { code, body: r.into_string().unwrap_or_default() }.into()),
        Err(e) => Err(anyhow!("{e}")),
    }
}
pub fn pair(base: &str, code: &str, device_name: &str) -> Result<Pairing> {
    let res = http("POST", &format!("{}/relay/v1/pair", base.trim_end_matches('/')), Some(&json!({"code": code.trim(), "name": device_name}).to_string()), None)?;
    let m: Value = serde_json::from_str(&res)?;
    Ok(Pairing { token: m["token"].as_str().ok_or_else(|| anyhow!("token"))?.into(), rnc: m["rnc"].as_str().unwrap_or("").into(), name: m["name"].as_str().unwrap_or("").into(), urls: parse_urls(&m["urls"]) })
}
pub fn info(base: &str, token: &str) -> Result<BTreeMap<String, Urls>> {
    let m: Value = serde_json::from_str(&http("GET", &format!("{}/relay/v1/info", base.trim_end_matches('/')), None, Some(token))?)?;
    Ok(parse_urls(&m["urls"]))
}

/// What a WebSocket session needs from the app: a DB connection of its own, the business RNC and a signer for the ARECF.
pub struct SessionCtx<'a> { pub conn: &'a mut Connection, pub my_rnc: Option<String>, pub signer: &'a dyn XmlSigner }

/// One WebSocket session: connect, hello, handle pushes until the socket drops or `stop` is set. "ping" every 30 s.
pub fn session(base: &str, token: &str, ctx: &mut SessionCtx, stop: &std::sync::atomic::AtomicBool, on_state: &dyn Fn(RelayState)) -> Result<()> {
    use std::sync::atomic::Ordering;
    use tungstenite::{client::IntoClientRequest, Message};
    let mut req = format!("{}/relay/v1/ws", ws_url(base.trim_end_matches('/'))).into_client_request()?;
    req.headers_mut().insert("Authorization", format!("Bearer {token}").parse()?);
    let (mut ws, _) = match tungstenite::connect(req) {
        Ok(x) => x,
        Err(tungstenite::Error::Http(r)) => return Err(HttpError { code: r.status().as_u16(), body: String::new() }.into()),
        Err(e) => bail!("{e}"),
    };
    set_read_timeout(ws.get_mut(), Some(std::time::Duration::from_secs(1)));
    ws.send(Message::text(json!({"type": "hello"}).to_string()))?;
    on_state(RelayState::Online);
    let mut last_ping = std::time::Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if last_ping.elapsed().as_secs() >= 30 { ws.send(Message::text("ping"))?; last_ping = std::time::Instant::now(); }
        match ws.read() {
            Ok(Message::Text(t)) => { if t.as_str() == "pong" { continue; } for o in handle(ctx.conn, ctx.my_rnc.as_deref(), ctx.signer, t.as_str(), ids::now_ms()) { ws.send(Message::text(o))?; } }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => bail!("{e}"),
        }
    }
    let _ = ws.close(None);
    Ok(())
}
fn set_read_timeout(s: &mut tungstenite::stream::MaybeTlsStream<std::net::TcpStream>, d: Option<std::time::Duration>) {
    use tungstenite::stream::MaybeTlsStream;
    match s { MaybeTlsStream::Plain(t) => { let _ = t.set_read_timeout(d); } MaybeTlsStream::Rustls(t) => { let _ = t.get_mut().set_read_timeout(d); } _ => {} }
}

/// Runs until `stop`. Backs off 2 s → 60 s on errors; stops for good on 401.
pub fn run(base: &str, token: &str, ctx: &mut SessionCtx, stop: &std::sync::atomic::AtomicBool, on_state: &dyn Fn(RelayState)) {
    use std::sync::atomic::Ordering;
    let mut backoff = 2_000u64;
    on_state(RelayState::Connecting);
    while !stop.load(Ordering::Relaxed) {
        let started = std::time::Instant::now();
        if let Err(e) = session(base, token, ctx, stop, on_state) {
            if e.downcast_ref::<HttpError>().is_some_and(|h| h.code == 401) { on_state(RelayState::Unauthorized); return; }
        }
        if stop.load(Ordering::Relaxed) { return; }
        on_state(RelayState::Offline);
        if started.elapsed().as_millis() > 60_000 { backoff = 2_000; }
        let until = std::time::Instant::now() + std::time::Duration::from_millis(backoff);
        while std::time::Instant::now() < until && !stop.load(Ordering::Relaxed) { std::thread::sleep(std::time::Duration::from_millis(200)); }
        backoff = (backoff * 2).min(60_000);
    }
}
