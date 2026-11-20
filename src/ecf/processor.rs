//! e-CF queue processing, ported 1:1 from `ecf/EcfProcessor.kt` and `SequenceRepo` (data/Repos.kt).
use super::cert::CertStore;
use super::sign::{structural_errors, XmlSigner};
use super::transport::{engine, *};
use super::xml::{self, *};
use crate::core::cart::TaxClass;
use crate::core::{ids, money};
use crate::data::repos::{self, business, setting, set_setting, Business};
use crate::data::rows::{one, query, scalar, Row};
use anyhow::{anyhow, Result};
use chrono::{FixedOffset, Local, NaiveDate, TimeZone, Utc};
use rusqlite::{params, Connection};
use std::collections::BTreeMap;

fn dr() -> FixedOffset { FixedOffset::west_opt(4 * 3600).unwrap() } // America/Santo_Domingo, no DST
fn ms_of(iso: &str) -> Option<i64> { chrono::DateTime::parse_from_rfc3339(iso).ok().map(|d| d.timestamp_millis()) }
fn dmy_local(iso: &str) -> String { ms_of(iso).and_then(|m| Local.timestamp_millis_opt(m).single()).map(|d| d.format("%d-%m-%Y").to_string()).unwrap_or_default() }
pub fn today_local() -> String { Local.timestamp_millis_opt(ids::now_ms()).single().map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_else(repos::today) }

// ---------------- sequences (rangos de e-NCF) ----------------
pub mod seq {
    use super::*;
    /// Ok, or the i18n key of the reason.
    pub fn add(c: &Connection, env: &str, typ: i64, from: i64, to: i64, expires_on: Option<&str>, auth_ref: Option<&str>) -> Result<(), &'static str> {
        // Accept dd-MM-yyyy (how DGII prints it) and store ISO yyyy-MM-dd.
        let exp = expires_on.map(str::trim).filter(|s| !s.is_empty()).map(|v| {
            let b = v.as_bytes();
            if b.len() == 10 && b[2] == b'-' && b[5] == b'-' && v.chars().filter(|c| c.is_ascii_digit()).count() == 8 { format!("{}-{}-{}", &v[6..], &v[3..5], &v[..2]) } else { v.to_string() }
        });
        if ![31, 32, 33, 34, 41, 43, 44, 45, 46, 47].contains(&typ) { return Err("seq_err_type"); }
        if from < 1 || to > 9_999_999_999 { return Err("seq_err_bounds"); }
        if to < from { return Err("seq_err_order"); }
        if exp.is_none() && (typ == 31 || typ == 33) { return Err("seq_err_need_exp"); }
        if let Some(e) = &exp { if NaiveDate::parse_from_str(e, "%Y-%m-%d").is_err() { return Err("seq_err_date"); } }
        let overlap = scalar(c, "SELECT COUNT(*) FROM encf_sequence_ranges WHERE environment=? AND ecf_type=? AND status<>'VOIDED' AND NOT (range_to<? OR range_from>?)",
            params![env, typ, from, to]).unwrap_or(1);
        if overlap > 0 { return Err("seq_err_overlap"); }
        c.execute("INSERT INTO encf_sequence_ranges(id,environment,ecf_type,range_from,range_to,next_value,expires_on,authorization_ref,status,created_at) VALUES(?,?,?,?,?,?,?,?,'ACTIVE',?)",
            params![ids::uuid_v7(), env, typ, from, to, from, exp, auth_ref, ids::iso()]).map_err(|_| "seq_err_bounds")?;
        Ok(())
    }
    pub fn list(c: &Connection, env: &str) -> Vec<Row> { query(c, "SELECT * FROM encf_sequence_ranges WHERE environment=? ORDER BY ecf_type, range_from", [env]).unwrap_or_default() }
    pub fn has_usable(c: &Connection, env: &str, typ: i64) -> bool {
        scalar(c, "SELECT COUNT(*) FROM encf_sequence_ranges WHERE environment=? AND ecf_type=? AND status='ACTIVE' AND next_value<=range_to AND (expires_on IS NULL OR expires_on>=?)",
            params![env, typ, today_local()]).unwrap_or(0) > 0
    }
    /// Gapless allocation inside the caller's transaction. e-NCF like E320000000001, or None if no usable range.
    pub fn allocate(c: &Connection, env: &str, typ: i64, sale_id: Option<&str>) -> Result<Option<String>> {
        c.execute("UPDATE encf_sequence_ranges SET status='EXPIRED' WHERE status='ACTIVE' AND expires_on IS NOT NULL AND expires_on<?", [today_local()])?;
        let Some(r) = one(c, "SELECT * FROM encf_sequence_ranges WHERE environment=? AND ecf_type=? AND status='ACTIVE' AND next_value<=range_to ORDER BY range_from LIMIT 1", params![env, typ])? else { return Ok(None) };
        let v = r.l("next_value"); let id = r.s("id");
        let exhausted = v + 1 > r.l("range_to");
        c.execute("UPDATE encf_sequence_ranges SET next_value=?, status=? WHERE id=?", params![v + 1, if exhausted { "EXHAUSTED" } else { "ACTIVE" }, id])?;
        let encf = format(typ, v);
        c.execute("INSERT INTO encf_allocations(encf,range_id,seq_value,sale_id,state,allocated_at) VALUES(?,?,?,?,'ASSIGNED',?)", params![encf, id, v, sale_id, ids::iso()])?;
        Ok(Some(encf))
    }
    /// Usage warnings: >=90% used or expiring within 30 days.
    pub fn warnings(c: &Connection, env: &str) -> Vec<String> {
        let today = NaiveDate::parse_from_str(&today_local(), "%Y-%m-%d").unwrap_or_default();
        list(c, env).into_iter().filter(|r| r.s("status") == "ACTIVE").filter_map(|r| {
            let used = r.l("next_value") - r.l("range_from"); let size = r.l("range_to") - r.l("range_from") + 1;
            let exp = r.str("expires_on").and_then(|e| NaiveDate::parse_from_str(&e, "%Y-%m-%d").ok());
            if used * 10 >= size * 9 { Some(format!("E{}: 90%", r.l("ecf_type"))) }
            else if exp.is_some_and(|e| e < today + chrono::Duration::days(30)) { Some(format!("E{}: {}", r.l("ecf_type"), exp.unwrap())) } else { None }
        }).collect()
    }
    pub fn format(typ: i64, v: i64) -> String { format!("E{typ:02}{v:010}") }
}

// ---------------- configuration ----------------
/// The demo mode ("Modo demostración") is gone from the app (Android 0.9.22 `DemoOff`). An install that still has dgii.mode=DEMO goes
/// back to its real setup without touching any data: provider if one is configured, own certificate if installed, otherwise not configured.
pub fn demo_off(c: &Connection, has_certificate: bool) -> Option<String> {
    if setting(c, "dgii.mode").as_deref() != Some("DEMO") { return None; }
    let mode = if setting(c, "dgii.provider.url").is_some_and(|u| !u.trim().is_empty()) { "PROVIDER" } else if has_certificate { "DIRECT" } else { "NONE" };
    let _ = crate::data::repos::set_setting(c, "dgii.mode", Some(mode));
    Some(mode.into())
}

/// Owner-entered DGII configuration (wizard). Stored in app_settings.
#[derive(Clone, Debug)]
pub struct DgiiConfig { pub mode: String, pub env: String, pub endpoints: DgiiEndpoints, pub provider_url: String, pub provider_key: String, pub tested: bool }
impl DgiiConfig {
    pub fn load(c: &Connection, certs: &CertStore) -> Self {
        let env = business(c).map(|b| b.env).or_else(|| setting(c, "dgii.env")).unwrap_or_else(|| "TESTECF".into());
        let g = |k: &str| setting(c, &format!("dgii.url.{k}.{env}")).unwrap_or_default();
        DgiiConfig {
            mode: setting(c, "dgii.mode").unwrap_or_else(|| "NONE".into()),
            endpoints: DgiiEndpoints::with_defaults(DgiiEndpoints { recepcion: g("recepcion"), recepcion_fc: g("recepcionFc"), seed: g("seed"), validate_seed: g("validateSeed"), track_status: g("trackStatus") }, &env),
            provider_url: setting(c, "dgii.provider.url").unwrap_or_default(), provider_key: certs.secret("dgii.provider.key").unwrap_or_default(),
            tested: setting(c, &format!("dgii.tested.{env}")).as_deref() == Some("1"), env,
        }
    }
}

/// Wizard checklist. Each step is independent so the owner sees exactly what is missing.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SetupStatus { pub business: bool, pub certificate: bool, pub ranges: bool, pub environment: bool, pub tested: bool, pub mode: String }
impl SetupStatus {
    pub fn complete(&self) -> bool {
        match self.mode.as_str() {
            "PROVIDER" => self.business && self.ranges && self.environment && self.tested,
            "DIRECT" => self.business && self.certificate && self.ranges && self.environment && self.tested,
            "DEMO" => self.business && self.ranges,
            _ => false,
        }
    }
    pub fn done_count(&self) -> usize { [self.business, self.certificate || self.mode == "PROVIDER", self.ranges, self.environment, self.tested].iter().filter(|b| **b).count() }
}

/// `allow_simulated`: the simulated "DEMO" mode exists only for tests. The app passes false: an old "DEMO" setting is treated as not configured (0.9.22).
pub struct EcfProcessor { pub certs: CertStore, pub allow_simulated: bool }
impl EcfProcessor {
    pub fn new(certs: CertStore) -> Self { EcfProcessor { certs, allow_simulated: false } }
    /// Tests only: the old practice mode with a simulated DGII.
    pub fn simulated(certs: CertStore) -> Self { EcfProcessor { certs, allow_simulated: true } }
    fn config(&self, c: &Connection) -> DgiiConfig {
        let mut cfg = DgiiConfig::load(c, &self.certs);
        if cfg.mode == "DEMO" && !self.allow_simulated { cfg.mode = "NONE".into(); }
        cfg
    }
    fn signer(&self) -> Result<Box<dyn XmlSigner + Send>> { Ok(Box::new(self.certs.signer()?)) }

    pub fn setup_status(&self, c: &Connection) -> SetupStatus {
        let cfg = self.config(c);
        SetupStatus {
            business: business(c).is_some_and(|b| b.address.is_some_and(|a| !a.trim().is_empty())), // DireccionEmisor is mandatory in the XSD
            certificate: self.certs.has(),
            ranges: seq::has_usable(c, &cfg.env, 32) || seq::has_usable(c, &cfg.env, 31),
            environment: setting(c, "dgii.env.confirmed").as_deref() == Some("1") && (cfg.mode != "DIRECT" || !cfg.endpoints.recepcion.trim().is_empty())
                && (cfg.mode != "PROVIDER" || !cfg.provider_url.trim().is_empty()),
            tested: cfg.tested, mode: cfg.mode,
        }
    }

    pub fn transport(&self, c: &Connection) -> Option<Box<dyn FiscalTransport>> {
        let cfg = self.config(c);
        match cfg.mode.as_str() {
            "DIRECT" => Some(Box::new(DgiiDirectTransport::new(cfg.endpoints, self.signer().unwrap_or_else(|_| Box::new(super::sign::NoSigner))))),
            "PROVIDER" => Some(Box::new(GenericProviderTransport::new(&cfg.provider_url, &cfg.provider_key))),
            "DEMO" if self.allow_simulated => Some(Box::new(SimulatedTransport)),
            _ => None,
        }
    }

    /// Allocate e-NCF, build, validate and (direct/demo) sign every PENDING_SETUP row that can be prepared now.
    pub fn prepare_all(&self, c: &mut Connection) -> Result<usize> {
        let cfg = self.config(c);
        let Some(biz) = business(c) else { return Ok(0) };
        if cfg.mode == "NONE" { return Ok(0); }
        let signs = cfg.mode != "PROVIDER";
        if signs && !self.certs.has() { return Ok(0); }
        let mut n = 0;
        for q in query(c, "SELECT * FROM e_cf_queue WHERE state='PENDING_SETUP' ORDER BY created_at", [])? {
            if !seq::has_usable(c, &cfg.env, q.l("ecf_type")) { continue; }
            if self.prepare_one(c, &q, &biz, &cfg, signs)? { n += 1 } else { break } // keep order: a refund must not jump ahead of its sale
        }
        Ok(n)
    }

    fn prepare_one(&self, c: &mut Connection, q: &Row, biz: &Business, cfg: &DgiiConfig, signs: bool) -> Result<bool> {
        let tx = c.transaction()?;
        let (sale_id, qid, typ) = (q.s("sale_id"), q.s("id"), q.l("ecf_type"));
        let sale = one(&tx, "SELECT * FROM sales WHERE id=?", [&sale_id])?.ok_or_else(|| anyhow!("sale {sale_id} missing"))?;
        let reference = if typ == 34 {
            let orig = one(&tx, "SELECT q.encf, s.created_at, s.total_minor + s.tip_minor total_minor FROM sales s JOIN e_cf_queue q ON q.sale_id=s.id WHERE s.id=?", [sale.str("original_sale_id")])?;
            let Some(oe) = orig.as_ref().and_then(|o| o.str("encf")) else { return Ok(false) };
            let o = orig.unwrap();
            // CodigoModificacion (Formato e-CF v1.0): 1 anula el NCF (devolución total), 3 corrige montos (devolución parcial)
            let full = (sale.l("total_minor") + sale.l("tip_minor")).abs() >= o.l("total_minor").abs();
            Some(EcfRef { encf_modified: oe, date_modified: dmy_local(&o.s("created_at")), modification_code: if full { 1 } else { 3 } })
        } else { None };
        let Some(encf) = seq::allocate(&tx, &cfg.env, typ, Some(&sale_id))? else { return Ok(false) };
        let range = one(&tx, "SELECT r.expires_on FROM encf_allocations a JOIN encf_sequence_ranges r ON r.id=a.range_id WHERE a.encf=?", [&encf])?;
        let expiry = range.and_then(|r| r.str("expires_on")).and_then(|e| NaiveDate::parse_from_str(&e, "%Y-%m-%d").ok()).map(|d| d.format("%d-%m-%Y").to_string());
        let lines = query(&tx, "SELECT * FROM sale_lines WHERE sale_id=? ORDER BY line_no", [&sale_id])?;
        let doc = build_doc(&tx, &sale, &lines, biz, typ, &encf, expiry, reference);
        let now = ids::iso();
        let r: Result<()> = (|| {
            // DR time; FechaHoraFirma goes INSIDE the signed XML
            let signed_at = dr().timestamp_millis_opt(ids::now_ms()).unwrap().format("%d-%m-%Y %H:%M:%S").to_string();
            let x = xml::build(&doc, &signed_at)?;
            let errs = structural_errors(&x, typ);
            if !errs.is_empty() { anyhow::bail!(errs.join(", ")); }
            if !signs {
                tx.execute("UPDATE e_cf_queue SET encf=?, environment=?, xml_unsigned=?, state='BUILT', updated_at=?, next_attempt_at=? WHERE id=?", params![encf, cfg.env, x, now, now, qid])?;
            } else {
                let signer = self.signer()?;
                let s = signer.sign(&x, "ECF")?;
                let rfce_kind = q.s("submission_kind") == "RFCE";
                let qr = if rfce_kind { qr_url::consumo(&cfg.env, &biz.rnc, &encf, doc.total_minor, &s.security_code) }
                    else { qr_url::standard(&cfg.env, &biz.rnc, sale.str("buyer_rnc").as_deref(), &encf, &doc.issue_date, doc.total_minor, &signed_at, &s.security_code) };
                let rfce = if rfce_kind { Some(signer.sign(&build_rfce(&doc, &s.security_code)?, "RFCE")?.xml) } else { None };
                tx.execute("UPDATE e_cf_queue SET encf=?, environment=?, xml_unsigned=?, xml_signed=?, rfce_signed=?, signed_at=?, security_code=?, qr_url=?,
                    state='SIGNED', updated_at=?, next_attempt_at=? WHERE id=?", params![encf, cfg.env, x, s.xml, rfce, signed_at, s.security_code, qr, now, now, qid])?;
            }
            Ok(())
        })();
        if let Err(e) = r {
            tx.execute("UPDATE e_cf_queue SET encf=?, state='DEAD', last_error=?, updated_at=? WHERE id=?", params![encf, e.to_string(), now, qid])?;
            tx.execute("UPDATE encf_allocations SET state='VOID_PENDING_ANECF' WHERE encf=?", [&encf])?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// "Enviar ya": ends the correction window now.
    pub fn send_now(c: &Connection, sale_id: &str) -> Result<()> { c.execute("UPDATE e_cf_queue SET hold_until=NULL, updated_at=? WHERE sale_id=? AND hold_until IS NOT NULL", params![ids::iso(), sale_id])?; Ok(()) }
    /// The signed RI was printed or shared: from now on a correction needs a Nota de Crédito.
    pub fn mark_delivered(c: &Connection, sale_id: &str) -> Result<()> { c.execute("UPDATE e_cf_queue SET delivered_at=COALESCE(delivered_at,?) WHERE sale_id=? AND encf IS NOT NULL", params![ids::iso(), sale_id])?; Ok(()) }
    /// e-NCF taken but voided before sending: report them with the ANECF in the OFV.
    pub fn pending_anecf(c: &Connection) -> Vec<String> { query(c, "SELECT encf FROM encf_allocations WHERE state='VOID_PENDING_ANECF' ORDER BY encf", []).unwrap_or_default().iter().filter_map(|r| r.str("encf")).collect() }

    /// Submit due rows. Idempotent: rows already SUBMITTED/ACCEPTED are never re-sent; signed XML is immutable.
    pub fn submit_due(c: &Connection, t: &dyn FiscalTransport, now_ms: i64) -> Result<usize> {
        let now = ids::iso_of(now_ms);
        c.execute("UPDATE e_cf_queue SET state='SIGNED' WHERE state='SUBMITTING' AND updated_at<?", [ids::iso_of(now_ms - engine::LEASE_MS)])?;
        let Some(biz) = business(c) else { return Ok(0) };
        let mut sent = 0;
        let due = query(c, "SELECT * FROM e_cf_queue WHERE state IN ('SIGNED','BUILT','FAILED_RETRYABLE') AND encf IS NOT NULL
            AND (next_attempt_at IS NULL OR next_attempt_at<=?1) AND (hold_until IS NULL OR hold_until<=?1)
            AND NOT EXISTS (SELECT 1 FROM sales n JOIN e_cf_queue oq ON oq.sale_id=n.original_sale_id WHERE n.id=e_cf_queue.sale_id AND oq.hold_until>?1)
            ORDER BY created_at LIMIT 50", [&now])?;
        let mut rng = rand::rng();
        for q in due {
            let id = q.s("id");
            c.execute("UPDATE e_cf_queue SET state='SUBMITTING', updated_at=? WHERE id=? AND state IN ('SIGNED','BUILT','FAILED_RETRYABLE') AND voided_at IS NULL", params![now, id])?;
            if one(c, "SELECT state FROM e_cf_queue WHERE id=?", [&id])?.and_then(|r| r.str("state")).as_deref() != Some("SUBMITTING") { continue; } // voided/claimed meanwhile
            let kind = q.s("submission_kind");
            let payload = (if kind == "RFCE" { q.str("rfce_signed") } else { None }).or(q.str("xml_signed")).or(q.str("xml_unsigned")).unwrap_or_default();
            let started = ids::iso();
            let r = t.submit(&kind, &xml::file_name(&biz.rnc, &q.s("encf")), &payload);
            let tr = engine::after_submit(&r);
            let attempts = q.l("attempts") + 1;
            let next = ids::iso_of(now_ms + if tr.retry { engine::backoff_ms(attempts, &mut rng) } else { engine::poll_delay_ms(0) });
            let contingency = if tr.retry && q.l("is_contingency") == 0 && attempts == 1 { 1 } else { q.l("is_contingency") };
            let deadline = (contingency == 1).then(|| q.str("submit_deadline_at").unwrap_or_else(|| ids::iso_of(ms_of(&q.s("created_at")).unwrap_or(now_ms) + engine::CONTINGENCY_WINDOW_MS)));
            let (rtrack, rcode, rqr) = match &r { SubmitResult::Received { track_id, security_code, qr } => (Some(track_id.clone()), security_code.clone(), qr.clone()), _ => (None, None, None) };
            c.execute("UPDATE e_cf_queue SET state=?, track_id=COALESCE(?,track_id), last_error=?, attempts=?, next_attempt_at=?, is_contingency=?, submit_deadline_at=?,
                provider_ref=COALESCE(?,provider_ref), security_code=COALESCE(security_code,?), qr_url=COALESCE(qr_url,?), updated_at=? WHERE id=?",
                params![tr.state, tr.track_id, tr.error, attempts, next, contingency, deadline, rtrack, rcode, rqr, ids::iso(), id])?;
            c.execute("INSERT INTO e_cf_attempts(id,queue_id,operation,response_body,error,started_at,finished_at) VALUES(?,?,'SUBMIT',?,?,?,?)",
                params![ids::uuid_v7(), id, rtrack, tr.error, started, ids::iso()])?;
            if tr.state == "SUBMITTED" { sent += 1; }
        }
        Ok(sent)
    }

    pub fn poll_status(c: &Connection, t: &dyn FiscalTransport, now_ms: i64) -> Result<usize> {
        let now = ids::iso_of(now_ms); let mut done = 0;
        for q in query(c, "SELECT * FROM e_cf_queue WHERE state='SUBMITTED' AND (next_attempt_at IS NULL OR next_attempt_at<=?) LIMIT 50", [&now])? {
            let id = q.s("id");
            let polls = scalar(c, "SELECT COUNT(*) FROM e_cf_attempts WHERE queue_id=? AND operation='STATUS'", [&id])?;
            let Some(track) = q.str("track_id") else { continue };
            let r = t.status(&track);
            c.execute("INSERT INTO e_cf_attempts(id,queue_id,operation,error,started_at) VALUES(?,?,'STATUS',?,?)", params![ids::uuid_v7(), id, r.to_string(), ids::iso()])?;
            match engine::after_status(&r) {
                Some(tr) => { c.execute("UPDATE e_cf_queue SET state=?, dgii_status=?, last_error=?, updated_at=? WHERE id=?", params![tr.state, r.to_string(), tr.error, ids::iso(), id])?; done += 1; }
                None => { c.execute("UPDATE e_cf_queue SET next_attempt_at=?, updated_at=? WHERE id=?", params![ids::iso_of(now_ms + engine::poll_delay_ms(polls + 1)), ids::iso(), id])?; }
            }
        }
        Ok(done)
    }

    pub fn counts(c: &Connection) -> BTreeMap<String, i64> {
        query(c, "SELECT state, COUNT(*) c FROM e_cf_queue GROUP BY state", []).unwrap_or_default().iter().map(|r| (r.s("state"), r.l("c"))).collect()
    }
    pub fn retry_now(c: &Connection, id: &str) -> Result<()> { c.execute("UPDATE e_cf_queue SET next_attempt_at=NULL, updated_at=? WHERE id=? AND state='FAILED_RETRYABLE'", params![ids::iso(), id])?; Ok(()) }
}

#[allow(clippy::too_many_arguments)]
pub fn build_doc(c: &Connection, sale: &Row, lines: &[Row], biz: &Business, typ: i64, encf: &str, seq_expiry: Option<String>, reference: Option<EcfRef>) -> EcfDoc {
    let tip = sale.l("tip_minor").abs();
    let tl = lines.iter().map(|l| {
        let tc = TaxClass::parse(&l.s("tax_class")).unwrap_or(TaxClass::ItbisStandard);
        let kind = l.str("item_id").and_then(|id| one(c, "SELECT kind FROM items WHERE id=?", [id]).ok().flatten()).and_then(|r| r.str("kind"));
        EcfLine { no: l.l("line_no"), name: l.s("description"), is_service: kind.as_deref() == Some("SERVICE"), qty_milli: l.l("qty_milli").abs(), unit: l.s("unit"),
            unit_price_minor: l.l("unit_price_minor"), discount_minor: l.l("discount_minor").abs(), amount_minor: l.l("net_minor").abs(),
            billing_indicator: match tc { TaxClass::ItbisStandard => billing::ITBIS1_18, TaxClass::ItbisReduced => billing::ITBIS2_16, TaxClass::ItbisExempt => billing::EXEMPT },
            propina: tip > 0 }
    }).collect();
    let sum = |tc: TaxClass, col: &str| lines.iter().filter(|l| l.s("tax_class") == tc.name()).map(|l| l.l(col).abs()).sum::<i64>();
    EcfDoc { typ, encf: encf.into(), seq_expiry, issue_date: dmy_local(&sale.s("created_at")),
        emisor: EcfParty { rnc: Some(biz.rnc.clone()), name: Some(biz.legal_name.clone()), address: biz.address.clone() },
        comprador: Some(EcfParty { rnc: sale.str("buyer_rnc"), name: sale.str("buyer_name"), address: None }), lines: tl,
        taxed_std_minor: sum(TaxClass::ItbisStandard, "net_minor"), taxed_red_minor: sum(TaxClass::ItbisReduced, "net_minor"), exempt_minor: sum(TaxClass::ItbisExempt, "net_minor"),
        itbis_std_minor: sum(TaxClass::ItbisStandard, "itbis_minor"), itbis_red_minor: sum(TaxClass::ItbisReduced, "itbis_minor"),
        total_minor: sale.l("total_minor").abs() + tip, payment_type: 1, reference, tip_minor: tip }
}

pub fn set(c: &Connection, k: &str, v: Option<&str>) { let _ = set_setting(c, k, v); }
#[allow(dead_code)] fn _u() { let _ = Utc::now(); let _ = money::xml(0); }
