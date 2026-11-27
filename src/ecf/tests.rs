//! Ports of EcfTest.kt, XsdValidationTest.kt, HoldTest.kt (processor parts) and RelayTest.kt.
//! The DGII XSDs and the JDK's XMLDSig validator are the oracles (tools/EcfCheck.java); those checks are skipped when no Java is found.
use super::cert::CertStore;
use super::processor::{seq, EcfProcessor};
use super::relay::{self, received};
use super::sign::{self, NoSigner, RsaSigner, XmlSigner};
use super::transport::{engine, DgiiDirectTransport, DgiiEndpoints, FiscalTransport, SimulatedTransport, StatusResult, SubmitResult, TestResult};
use super::xml::{self, EcfRef};
use crate::core::cart::{self, CartLine, Discount, TaxClass, TIP_BP};
use crate::core::ids;
use crate::data::rows::{one, query, scalar, Row};
use crate::data::sales::{self, send_hold, VoidResult};
use crate::data::{db, repos::{self, Business, CheckoutRequest, PaymentIn}};
use rand::{rngs::StdRng, SeedableRng};
use rusqlite::Connection;
use std::io::Write;
use std::path::{Path, PathBuf};

const MIN: i64 = 60_000;
pub(crate) fn fixture(n: &str) -> Vec<u8> { std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(n)).unwrap() }
pub(crate) fn tablet_certs() -> CertStore { let s = CertStore::memory(); s.import(&fixture("tablet.p12"), "testpass".into(), ids::now_ms()).unwrap(); s }
fn supplier() -> RsaSigner { let s = CertStore::memory(); s.import(&fixture("supplier.p12"), "testpass".into(), ids::now_ms()).unwrap(); s.signer().unwrap() }
fn now() -> i64 { ids::now_ms() }

// ---------------- Java oracle ----------------
fn java() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = vec![];
    if let Ok(h) = std::env::var("JAVA_HOME") { c.push(Path::new(&h).join("bin/java")); }
    if let Ok(h) = std::env::var("HOME") { c.push(Path::new(&h).join("jdk17/bin/java")); }
    c.push("java".into());
    c.into_iter().find(|j| std::process::Command::new(j).arg("-version").output().is_ok_and(|o| o.status.success()))
}
/// Runs checks in one JVM: ("xsd", Some("e32.xsd"), xml) or ("dsig", None, xml). None when Java is missing.
fn oracle(jobs: &[(&str, Option<&str>, &str)]) -> Option<Vec<String>> {
    let Some(j) = java() else { assert!(std::env::var("ECF_ORACLE_REQUIRED").is_err(), "CI requires the Java oracle"); eprintln!("java not found: XSD/XMLDSig oracle skipped"); return None };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = tempfile::tempdir().unwrap();
    let mut input = String::new();
    for (i, (kind, xsd, x)) in jobs.iter().enumerate() {
        let p = dir.path().join(format!("{i}.xml")); std::fs::write(&p, x).unwrap();
        match xsd { Some(s) => input += &format!("{kind}\t{}\t{}\n", root.join("tests/resources/xsd").join(s).display(), p.display()), None => input += &format!("{kind}\t{}\n", p.display()) }
    }
    let mut ch = std::process::Command::new(j).arg(root.join("tools/EcfCheck.java")).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
    ch.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = String::from_utf8(ch.wait_with_output().unwrap().stdout).unwrap();
    let v: Vec<String> = out.lines().map(String::from).collect();
    assert_eq!(jobs.len(), v.len(), "oracle output: {out}");
    Some(v)
}
fn assert_valid(xsd: &str, x: &str, name: &str) {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/ecf-samples"); let _ = std::fs::create_dir_all(&out); let _ = std::fs::write(out.join(name), x);
    if let Some(r) = oracle(&[("xsd", Some(xsd), x), ("dsig", None, x)]) {
        assert_eq!("OK", r[0], "{name} vs {xsd}:\n{x}"); assert!(r[1].starts_with("OK"), "{name} XMLDSig: {}", r[1]);
    }
}

// ---------------- fixtures ----------------
struct Env { c: Connection, proc: EcfProcessor }
fn env() -> Env { Env { c: db::open_memory().unwrap(), proc: EcfProcessor::simulated(tablet_certs()) } }
impl Env {
    fn checkout(&mut self, key: &str, lines: &[CartLine], g: Option<Discount>, tip: i32, rnc: Option<&str>, name: Option<&str>) -> String {
        let t = cart::totals(lines, g, tip);
        repos::checkout(&mut self.c, &CheckoutRequest { idempotency_key: key, totals: &t, payments: &[PaymentIn::new("CASH", t.total_minor())], buyer_rnc: rnc, buyer_name: name, note: None }).unwrap()
    }
    fn sell(&mut self, key: &str, rnc: Option<&str>) -> String {
        self.checkout(key, &[CartLine::new("a", "Café & pan <grande>", 2000, 7500, TaxClass::ItbisStandard, 1800)], None, 0, rnc, rnc.map(|_| "ACME SRL"))
    }
    fn setup_demo(&self) {
        repos::save_business(&self.c, &Business { legal_name: "Colmado Prueba SRL".into(), trade_name: None, rnc: "101000001".into(), address: Some("Calle 1".into()), phone: None, env: "TESTECF".into() }).unwrap();
        repos::set_setting(&self.c, send_hold::KEY, Some("0")).unwrap(); repos::set_setting(&self.c, "dgii.mode", Some("DEMO")).unwrap();
        seq::add(&self.c, "TESTECF", 32, 1, 100, None, None).unwrap(); seq::add(&self.c, "TESTECF", 31, 1, 100, Some("2099-12-31"), None).unwrap(); seq::add(&self.c, "TESTECF", 34, 1, 100, None, None).unwrap();
    }
    fn prepare(&mut self) -> usize { self.proc.prepare_all(&mut self.c).unwrap() }
    fn submit(&self, t: &dyn FiscalTransport, at: i64) -> usize { EcfProcessor::submit_due(&self.c, t, at).unwrap() }
    fn q1(&self) -> Row { one(&self.c, "SELECT * FROM e_cf_queue ORDER BY created_at LIMIT 1", []).unwrap().unwrap() }
    fn q(&self, sale: &str) -> Row { one(&self.c, "SELECT * FROM e_cf_queue WHERE sale_id=?", [sale]).unwrap().unwrap() }
    fn counts(&self) -> Vec<(String, i64)> { EcfProcessor::counts(&self.c).into_iter().collect() }
}
fn dsig_ok(x: &str) -> Option<bool> { oracle(&[("dsig", None, x)]).map(|r| r[0].starts_with("OK")) }

// ================ EcfTest ================
#[test] fn backoff_bounded_and_growing() {
    let mut r = StdRng::seed_from_u64(1);
    for a in 0..=30 { let v = engine::backoff_ms(a, &mut r); assert!(v >= engine::BASE_MS / 3 && v <= engine::CAP_MS); }
    assert_eq!(*engine::POLL_MS.last().unwrap(), engine::poll_delay_ms(99));
    assert_eq!("SUBMITTED", engine::after_submit(&SubmitResult::received("t")).state);
    assert!(engine::after_submit(&SubmitResult::Retryable("x".into())).retry); assert!(engine::after_status(&StatusResult::Pending).is_none());
}
#[test] fn sales_wait_in_pending_setup_until_configured() {
    let mut e = env(); e.sell("a", None); assert_eq!(0, e.prepare()); assert_eq!(vec![("PENDING_SETUP".to_string(), 1)], e.counts());
    assert!(!e.proc.setup_status(&e.c).complete());
    e.setup_demo(); assert!(e.proc.setup_status(&e.c).complete());
    assert_eq!(1, e.prepare()); assert_eq!(vec![("SIGNED".to_string(), 1)], e.counts());
}
#[test] fn signed_xml_and_rfce_verify_with_jdk_dsig() {
    let mut e = env(); e.setup_demo(); e.sell("a", None); e.prepare();
    let q = e.q1();
    assert_eq!("E320000000001", q.s("encf"));
    assert!(sign::verify(&q.s("xml_signed"), now()).ok); assert!(sign::verify(&q.s("rfce_signed"), now()).ok);
    if let Some(r) = oracle(&[("dsig", None, &q.s("xml_signed")), ("dsig", None, &q.s("rfce_signed"))]) { assert!(r.iter().all(|v| v.starts_with("OK")), "{r:?}"); }
    assert!(q.s("xml_signed").contains("Café &amp; pan &lt;grande&gt;"));
    assert!(sign::structural_errors(&q.s("xml_unsigned"), 32).is_empty());
    assert!(q.s("qr_url").contains("encf=E320000000001") && q.s("qr_url").contains("montototal=177.00"));
    assert_eq!(6, q.s("security_code").len());
}
#[test] fn tampered_xml_fails_verification() {
    let mut e = env(); e.setup_demo(); e.sell("a", None); e.prepare();
    let bad = e.q1().s("xml_signed").replace("177.00", "1.00");
    assert_eq!(Some("digest"), sign::verify(&bad, now()).reason);
    if let Some(ok) = dsig_ok(&bad) { assert!(!ok); }
}
#[test] fn full_queue_flow_idempotent_and_refund_ordered() {
    let mut e = env(); e.setup_demo(); let s = e.sell("a", Some("131000002")); sales::refund(&mut e.c, &s, "CASH", "r").unwrap();
    assert_eq!(2, e.prepare());
    let types: Vec<(i64, String)> = query(&e.c, "SELECT ecf_type, encf FROM e_cf_queue ORDER BY created_at", []).unwrap().iter().map(|r| (r.l("ecf_type"), r.s("encf"))).collect();
    assert_eq!(vec![(31, "E310000000001".to_string()), (34, "E340000000001".to_string())], types);
    assert!(one(&e.c, "SELECT xml_unsigned FROM e_cf_queue WHERE ecf_type=34", []).unwrap().unwrap().s("xml_unsigned").contains("E310000000001"));
    let far = now() + 3_600_000;
    assert_eq!(2, e.submit(&SimulatedTransport, far)); assert_eq!(0, e.submit(&SimulatedTransport, far));
    assert_eq!(2, EcfProcessor::poll_status(&e.c, &SimulatedTransport, far + 3_600_000).unwrap()); assert_eq!(vec![("ACCEPTED".to_string(), 2)], e.counts());
}
struct Flaky;
impl FiscalTransport for Flaky {
    fn label(&self) -> &str { "flaky" }
    fn submit(&self, _: &str, _: &str, _: &str) -> SubmitResult { SubmitResult::Retryable("offline".into()) }
    fn status(&self, t: &str) -> StatusResult { SimulatedTransport.status(t) }
    fn test_connection(&self) -> TestResult { SimulatedTransport.test_connection() }
}
#[test] fn retryable_failure_backs_off_and_marks_contingency() {
    let mut e = env(); e.setup_demo(); e.sell("a", None); e.prepare();
    let t = now() + 60_000;
    e.submit(&Flaky, t);
    let q = e.q1();
    assert_eq!("FAILED_RETRYABLE", q.s("state")); assert_eq!(1, q.l("is_contingency")); assert!(q.str("submit_deadline_at").is_some());
    assert_eq!(0, e.submit(&Flaky, t)); // not due yet
    assert_eq!(1, e.submit(&SimulatedTransport, t + engine::CAP_MS + 1));
}
#[test] fn no_signing_without_certificate() {
    let mut e = env(); e.proc = EcfProcessor::simulated(CertStore::memory()); e.setup_demo(); repos::set_setting(&e.c, "dgii.mode", Some("DIRECT")).unwrap(); e.sell("a", None);
    assert_eq!(0, e.prepare()); assert!(e.q1().str("encf").is_none());
    assert!(NoSigner.sign("<ECF/>", "ECF").is_err());
}
#[test] fn direct_transport_refuses_missing_urls() {
    let ep = DgiiEndpoints { recepcion: "".into(), recepcion_fc: "".into(), seed: "".into(), validate_seed: "".into(), track_status: "".into() };
    let r = DgiiDirectTransport::new(ep, Box::new(tablet_certs().signer().unwrap())).submit("ECF", "x.xml", "<ECF/>");
    assert!(matches!(r, SubmitResult::NotConfigured(_)));
}

// ================ certificate store ================
#[test] fn p12_import_modern_legacy_wrong_password_and_expired() {
    let s = CertStore::memory();
    assert!(!s.has());
    assert_eq!("cert_err_password", s.import(&fixture("tablet.p12"), "nope".into(), now()).unwrap_err().key);
    assert_eq!("cert_err_expired", s.import(&fixture("expired.p12"), "testpass".into(), now()).unwrap_err().key);
    assert!(!s.has());
    let i = s.import(&fixture("tablet-legacy.p12"), "testpass".into(), now()).unwrap();
    assert!(i.subject.contains("Test Only"), "{}", i.subject); assert!(s.has());
    let i2 = s.import(&fixture("tablet.p12"), "testpass".into(), now()).unwrap(); assert_eq!(i, i2);
    assert!(s.signer().unwrap().sign("<ECF><A>1</A></ECF>", "ECF").is_ok());
    s.put_secret("dgii.provider.key", "k").unwrap(); assert_eq!(Some("k".into()), s.secret("dgii.provider.key"));
    s.remove(); assert!(!s.has()); assert!(s.signer().is_err());
}

// ================ XsdValidationTest ================
fn setup_full(e: &Env) {
    repos::save_business(&e.c, &Business { legal_name: "Colmado Prueba & Hijos SRL".into(), trade_name: Some("La Esquina".into()), rnc: "101000001".into(),
        address: Some("Calle Duarte #12, Los Mina, Santo Domingo Este".into()), phone: Some("8095551234".into()), env: "TESTECF".into() }).unwrap();
    repos::set_setting(&e.c, "dgii.mode", Some("DEMO")).unwrap();
    for t in [31, 32, 33, 34] { seq::add(&e.c, "TESTECF", t, 1, 1000, Some("2099-12-31"), None).unwrap(); }
}
/// Mixed cart: 18 %, 16 %, exempt, weighed (3-decimal qty), line + global discount, special chars.
fn sell_mixed(e: &mut Env, key: &str, rnc: Option<&str>, name: Option<&str>) -> String {
    let mut c = CartLine::new("c", "Arroz selecto de primera calidad 100% dominicano con un nombre larguísimo que pasa de ochenta letras", 1255, 4500, TaxClass::ItbisExempt, 0); c.unit = "LB".into();
    let ls = [CartLine::new("a", "Café <Santo Domingo> & pan", 2000, 7500, TaxClass::ItbisStandard, 1800),
        CartLine::new("b", "Yogur", 1000, 6000, TaxClass::ItbisReduced, 1600).with_discount(Some(Discount::Amount(500))), c,
        CartLine::new("d", "Refresco", 3000, 5900, TaxClass::ItbisStandard, 1800).inclusive(true)];
    e.checkout(key, &ls, Some(Discount::Amount(333)), 0, rnc, name)
}
#[test] fn e32_and_rfce_signed_are_xsd_valid() {
    let mut e = env(); setup_full(&e); sell_mixed(&mut e, "k1", None, None); assert_eq!(1, e.prepare());
    let q = e.q1(); assert_eq!("SIGNED", q.s("state"), "{:?}", q.str("last_error"));
    assert_valid("e32.xsd", &q.s("xml_signed"), "E32.xml"); assert_valid("rfce32.xsd", &q.s("rfce_signed"), "RFCE32.xml");
    assert_eq!(6, q.s("security_code").len());
}
#[test] fn e31_and_e34_signed_are_xsd_valid() {
    let mut e = env(); setup_full(&e); let s = sell_mixed(&mut e, "k1", Some("131000002"), Some("ACME Dominicana SRL")); sales::refund(&mut e.c, &s, "CASH", "devolución").unwrap();
    assert_eq!(2, e.prepare());
    let rows = query(&e.c, "SELECT * FROM e_cf_queue ORDER BY created_at", []).unwrap();
    for r in &rows { assert_eq!("SIGNED", r.s("state"), "{:?}", r.str("last_error")); }
    assert_valid("e31.xsd", &rows[0].s("xml_signed"), "E31.xml"); assert_valid("e34.xsd", &rows[1].s("xml_signed"), "E34.xml");
    assert!(rows[1].s("xml_signed").contains("<IndicadorNotaCredito>0</IndicadorNotaCredito>"));
}
fn sell_bar(e: &mut Env, key: &str, rnc: Option<&str>, name: Option<&str>) -> String {
    let ls = [CartLine::new("a", "GP Honey", 2000, 35400, TaxClass::ItbisStandard, 1800).inclusive(true), CartLine::new("b", "Expreso Martini", 1000, 41300, TaxClass::ItbisStandard, 1800).inclusive(true)];
    let t = cart::totals(&ls, None, TIP_BP); assert_eq!(9500, t.tip_minor); assert_eq!(35400 * 2 + 41300 + 9500, t.total_minor());
    e.checkout(key, &ls, None, TIP_BP, rnc, name)
}
#[test] fn propina_e32_rfce_e31_e34_are_xsd_valid() {
    let mut e = env(); setup_full(&e); sell_bar(&mut e, "p1", None, None);
    assert_eq!(1, e.prepare());
    let q = e.q1(); assert_eq!("SIGNED", q.s("state"), "{:?}", q.str("last_error"));
    let x = q.s("xml_signed");
    assert_valid("e32.xsd", &x, "E32-propina.xml"); assert_valid("rfce32.xsd", &q.s("rfce_signed"), "RFCE32-propina.xml");
    assert!(x.contains("<MontoGravadoTotal>950.00</MontoGravadoTotal>")); assert!(x.contains("<TotalITBIS>171.00</TotalITBIS>"));
    assert!(x.contains("<MontoImpuestoAdicional>95.00</MontoImpuestoAdicional><ImpuestosAdicionales><ImpuestoAdicional><TipoImpuesto>001</TipoImpuesto><TasaImpuestoAdicional>10.00</TasaImpuestoAdicional><OtrosImpuestosAdicionales>95.00</OtrosImpuestosAdicionales></ImpuestoAdicional></ImpuestosAdicionales><MontoTotal>1216.00</MontoTotal>"));
    assert_eq!(2, x.matches("<TablaImpuestoAdicional><ImpuestoAdicional><TipoImpuesto>001</TipoImpuesto></ImpuestoAdicional></TablaImpuestoAdicional><MontoItem>").count());
    assert!(q.s("rfce_signed").contains("<MontoImpuestoAdicional>95.00</MontoImpuestoAdicional>"));
    assert!(q.s("qr_url").contains("montototal=1216.00"));
    let s = sell_bar(&mut e, "p2", Some("131000002"), Some("ACME Dominicana SRL")); sales::refund(&mut e.c, &s, "CASH", "dev-p2").unwrap();
    assert_eq!(2, e.prepare());
    let rows: Vec<Row> = query(&e.c, "SELECT * FROM e_cf_queue ORDER BY created_at", []).unwrap().into_iter().skip(1).collect();
    for r in &rows { assert_eq!("SIGNED", r.s("state"), "{:?}", r.str("last_error")); }
    assert_valid("e31.xsd", &rows[0].s("xml_signed"), "E31-propina.xml"); assert_valid("e34.xsd", &rows[1].s("xml_signed"), "E34-propina.xml");
    assert!(rows[1].s("xml_signed").contains("<OtrosImpuestosAdicionales>95.00</OtrosImpuestosAdicionales></ImpuestoAdicional></ImpuestosAdicionales><MontoTotal>1216.00</MontoTotal>"));
    assert!(rows[1].s("xml_signed").contains("<CodigoModificacion>1</CodigoModificacion>"));
}
#[test] fn no_propina_means_no_impuesto_adicional() {
    let mut e = env(); setup_full(&e); sell_mixed(&mut e, "k1", None, None); e.prepare();
    assert!(!e.q1().s("xml_signed").contains("ImpuestoAdicional"));
}
#[test] fn e33_signed_is_xsd_valid() {
    let mut e = env(); setup_full(&e); let s = sell_mixed(&mut e, "k1", Some("131000002"), Some("ACME Dominicana SRL"));
    let sale = sales::sale(&e.c, &s).unwrap().unwrap();
    let doc = super::processor::build_doc(&e.c, &sale, &sales::lines(&e.c, &s).unwrap(), &repos::business(&e.c).unwrap(), 33, "E330000000001", Some("31-12-2099".into()),
        Some(EcfRef { encf_modified: "E310000000001".into(), date_modified: "30-10-2026".into(), modification_code: 3 }));
    let x = tablet_certs().signer().unwrap().sign(&xml::build(&doc, "30-10-2026 10:00:00").unwrap(), "ECF").unwrap().xml;
    assert_valid("e33.xsd", &x, "E33.xml");
}
#[test] fn unsigned_is_rejected_by_xsd_as_expected() {
    let mut e = env(); setup_full(&e); sell_mixed(&mut e, "k1", None, None); e.prepare();
    if let Some(r) = oracle(&[("xsd", Some("e32.xsd"), &e.q1().s("xml_unsigned"))]) { assert_ne!("OK", r[0]); }
}
#[test] fn broken_documents_fail_xsd() {
    let mut e = env(); setup_full(&e); sell_mixed(&mut e, "k1", None, None); e.prepare();
    let x = e.q1().s("xml_signed");
    let no_fhf = regex::Regex::new("<FechaHoraFirma>[^<]*</FechaHoraFirma>").unwrap().replace(&x, "").to_string();
    let bad_unit = x.replace("<UnidadMedida>43</UnidadMedida>", "<UnidadMedida>UND</UnidadMedida>");
    assert_ne!(x, bad_unit);
    if let Some(r) = oracle(&[("xsd", Some("e32.xsd"), &bad_unit), ("xsd", Some("e32.xsd"), &no_fhf)]) { assert_ne!("OK", r[0]); assert_ne!("OK", r[1]); }
}
const MY_RNC: &str = "131234567";
fn ecf_in(encf: &str, comprador: &str, extra: &str) -> String {
    format!("<ECF><Encabezado><Version>1.0</Version><IdDoc><TipoeCF>31</TipoeCF><eNCF>{encf}</eNCF></IdDoc><Emisor><RNCEmisor>101000001</RNCEmisor>\
<RazonSocialEmisor>Proveedor SRL</RazonSocialEmisor><FechaEmision>01-10-2026</FechaEmision></Emisor><Comprador><RNCComprador>{comprador}</RNCComprador></Comprador>\
<Totales><MontoTotal>118.00</MontoTotal><TotalITBIS>18.00</TotalITBIS></Totales>{extra}</Encabezado></ECF>")
}
fn ecf() -> String { ecf_in("E310000000001", MY_RNC, "") }
fn signed(x: &str) -> String { supplier().sign(x, "ECF").unwrap().xml }
#[test] fn arecf_and_semilla_signed_are_xsd_valid() {
    let mut c = db::open_memory().unwrap(); let tablet = tablet_certs().signer().unwrap();
    let ack = relay::on_ecf(&mut c, Some(MY_RNC), &tablet, "testecf", &signed(&ecf()), false, now()).unwrap();
    assert_valid("arecf.xsd", &ack.arecf, "ARECF.xml");
    let seed = "<SemillaModel><valor>abc123==</valor><fecha>2026-10-30T10:00:00.000-04:00</fecha></SemillaModel>";
    assert_valid("semilla.xsd", &tablet.sign(seed, "SemillaModel").unwrap().xml, "Semilla.xml");
}

// ================ HoldTest (processor parts) ================
fn hold_env() -> Env {
    let e = env();
    repos::save_business(&e.c, &Business { legal_name: "Colmado Prueba SRL".into(), trade_name: None, rnc: "101000001".into(), address: Some("Calle 1".into()), phone: None, env: "TESTECF".into() }).unwrap();
    repos::set_setting(&e.c, "dgii.mode", Some("DEMO")).unwrap(); seq::add(&e.c, "TESTECF", 32, 1, 100, None, None).unwrap(); seq::add(&e.c, "TESTECF", 34, 1, 100, None, None).unwrap();
    e
}
fn pan(e: &mut Env, key: &str) -> String { e.checkout(key, &[CartLine::new("a", "Pan", 2000, 7500, TaxClass::ItbisStandard, 1800)], None, 0, None, None) }
fn cash(c: &Connection) -> i64 { scalar(c, "SELECT COALESCE(SUM(amount_minor),0) FROM cash_ledger", []).unwrap() }
#[test] fn worker_respects_hold_then_sends() {
    let mut e = hold_env(); let s = pan(&mut e, "a"); assert_eq!(1, e.prepare());
    assert_eq!("SIGNED", e.q(&s).s("state")); assert!(e.q(&s).str("qr_url").is_some());
    assert_eq!(0, e.submit(&SimulatedTransport, now() + 29 * MIN)); assert_eq!(0, e.q(&s).l("attempts"));
    assert_eq!(1, e.submit(&SimulatedTransport, now() + 31 * MIN));
}
#[test] fn send_now_releases_hold() {
    let mut e = hold_env(); let s = pan(&mut e, "a"); e.prepare();
    EcfProcessor::send_now(&e.c, &s).unwrap(); assert_eq!(1, e.submit(&SimulatedTransport, now() + 1_000));
    assert!(!sales::correctable(&e.c, &s).unwrap());
}
#[test] fn voided_before_setup_never_takes_a_number() {
    let mut e = env(); let s = pan(&mut e, "a");
    assert_eq!(VoidResult::Deleted, sales::void_in_window(&mut e.c, &s, "v1").unwrap());
    let h = hold_env(); let mut e = Env { c: e.c, proc: h.proc };
    repos::set_setting(&e.c, "dgii.mode", Some("DEMO")).unwrap(); repos::save_business(&e.c, &repos::business(&h.c).unwrap()).unwrap(); seq::add(&e.c, "TESTECF", 32, 1, 100, None, None).unwrap();
    assert_eq!(0, e.prepare()); assert_eq!(0, scalar(&e.c, "SELECT COUNT(*) FROM encf_allocations", []).unwrap());
}
#[test] fn delete_signed_not_delivered_voids_number_anecf_and_numbering_stays_consistent() {
    let mut e = hold_env(); let a = pan(&mut e, "a"); e.prepare(); assert_eq!("E320000000001", e.q(&a).s("encf"));
    assert_eq!(VoidResult::NumberVoided, sales::void_in_window(&mut e.c, &a, "v").unwrap());
    assert_eq!("ANECF", e.q(&a).s("void_mode")); assert_eq!("DEAD", e.q(&a).s("state"));
    assert_eq!(vec!["E320000000001".to_string()], EcfProcessor::pending_anecf(&e.c));
    let b = pan(&mut e, "b"); e.prepare(); assert_eq!("E320000000002", e.q(&b).s("encf"));
    assert_eq!(1, e.submit(&SimulatedTransport, now() + 61 * MIN)); assert_eq!(0, e.q(&a).l("attempts"));
}
#[test] fn delete_after_print_makes_nc34_sent_after_original() {
    let mut e = hold_env(); let a = pan(&mut e, "a"); e.prepare(); EcfProcessor::mark_delivered(&e.c, &a).unwrap();
    assert_eq!(VoidResult::CreditNote, sales::void_in_window(&mut e.c, &a, "v").unwrap()); e.prepare();
    let nc = one(&e.c, "SELECT * FROM sales WHERE original_sale_id=?", [&a]).unwrap().unwrap();
    assert_eq!("REFUND", nc.s("kind")); assert_eq!(34, nc.l("ecf_type"));
    assert!(e.q(&nc.s("id")).s("xml_unsigned").contains("E320000000001"));
    assert!(e.q(&a).str("hold_until").is_none()); assert!(e.q(&nc.s("id")).str("hold_until").is_none());
    assert_eq!(2, e.submit(&SimulatedTransport, now() + 1_000));
    let order: Vec<i64> = query(&e.c, "SELECT q.ecf_type FROM e_cf_attempts at JOIN e_cf_queue q ON q.id=at.queue_id ORDER BY at.started_at, q.created_at", []).unwrap().iter().map(|r| r.l("ecf_type")).collect();
    assert_eq!(vec![32, 34], order); assert_eq!(0, cash(&e.c));
}
#[test] fn edit_replaces_within_window() {
    let mut e = hold_env(); let a = pan(&mut e, "a"); e.prepare();
    let lines: Vec<CartLine> = sales::edit_cart(&sales::lines(&e.c, &a).unwrap()).into_iter().map(|mut l| { l.qty_milli = 3000; l }).collect();
    let b = e.checkout("b", &lines, None, 0, None, None);
    assert_eq!(VoidResult::NumberVoided, sales::void_in_window(&mut e.c, &a, &format!("edit-{b}")).unwrap()); e.prepare();
    assert_eq!("E320000000002", e.q(&b).s("encf")); assert_eq!(cart::totals(&lines, None, 0).total_minor(), cash(&e.c));
}
#[test] fn blocked_after_sending() {
    let mut e = hold_env(); let a = pan(&mut e, "a"); e.prepare();
    e.submit(&SimulatedTransport, now() + 31 * MIN);
    assert!(!sales::correctable(&e.c, &a).unwrap());
    assert_eq!(VoidResult::AlreadySent, sales::void_in_window(&mut e.c, &a, "v").unwrap()); assert!(e.q(&a).str("void_mode").is_none());
}
#[test] fn refund_of_held_sale_releases_hold_so_nc_never_goes_first() {
    let mut e = hold_env(); let a = pan(&mut e, "a"); sales::refund(&mut e.c, &a, "CASH", "r").unwrap(); e.prepare();
    assert!(e.q(&a).str("hold_until").is_none()); assert_eq!(2, e.submit(&SimulatedTransport, now() + 1_000));
}

// ================ RelayTest ================
#[test] fn verifier_accepts_good_rejects_tampered_and_unsigned() {
    let good = signed(&ecf());
    assert!(sign::verify(&good, now()).ok);
    assert!(sign::verify(&format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{good}"), now()).ok);
    assert_eq!(Some("digest"), sign::verify(&good.replace("118.00", "1.00"), now()).reason);
    assert_eq!(Some("sin_firma"), sign::verify(&ecf(), now()).reason);
    let bad = regex::Regex::new("<SignatureValue>.{8}").unwrap().replace(&good, "<SignatureValue>AAAAAAAA").to_string();
    assert_eq!(Some("firma"), sign::verify(&bad, now()).reason);
    if let Some(ok) = dsig_ok(&good) { assert!(ok); }
}
#[test] fn incoming_accepts_and_signs_arecf_with_tablet_cert() {
    let mut c = db::open_memory().unwrap(); let certs = tablet_certs(); let tablet = certs.signer().unwrap();
    let ack = relay::on_ecf(&mut c, Some(MY_RNC), &tablet, "testecf", &signed(&ecf()), false, now()).unwrap();
    assert_eq!(0, ack.estado); assert!(ack.motivo.is_none());
    let v = sign::verify(&ack.arecf, now()); assert!(v.ok); assert_eq!(certs.cert_der(), v.cert_der);
    assert!(ack.arecf.contains("<eNCF>E310000000001</eNCF>"));
    let l = received::list(&c, 100); assert_eq!(1, l.len()); assert_eq!(11800, l[0].l("monto_total_minor")); assert_eq!("Proveedor SRL", l[0].s("razon_social_emisor"));
}
#[test] fn incoming_motivos_1_to_4() {
    let mut c = db::open_memory().unwrap(); let t = tablet_certs().signer().unwrap();
    let mut on = |x: &str| relay::on_ecf(&mut c, Some(MY_RNC), &t, "testecf", x, false, now()).unwrap();
    assert_eq!(Some(1), on(&signed("<ECF><Encabezado><Version>1.0</Version></Encabezado></ECF>")).motivo);
    assert_eq!(Some(1), on("not xml").motivo);
    assert_eq!(Some(2), on(&signed(&ecf_in("E310000000002", MY_RNC, "")).replace("118.00", "1.00")).motivo);
    assert_eq!(Some(4), on(&signed(&ecf_in("E310000000003", "40212345678", ""))).motivo);
    assert_eq!(0, on(&signed(&ecf_in("E310000000004", MY_RNC, ""))).estado);
    assert_eq!(Some(3), on(&signed(&ecf_in("E310000000004", MY_RNC, "<X/>"))).motivo);
}
#[test] fn incoming_is_idempotent_for_the_same_document() {
    let mut c = db::open_memory().unwrap(); let t = tablet_certs().signer().unwrap(); let x = signed(&ecf());
    let a = relay::on_ecf(&mut c, Some(MY_RNC), &t, "testecf", &x, false, now()).unwrap();
    let b = relay::on_ecf(&mut c, Some(MY_RNC), &t, "testecf", &x, false, now() + 5_000).unwrap();
    assert_eq!(a.arecf, b.arecf); assert_eq!(1, received::list(&c, 100).len());
}
#[test] fn received_is_append_only_and_kept_ten_years() {
    let mut c = db::open_memory().unwrap(); let t = tablet_certs().signer().unwrap();
    relay::on_ecf(&mut c, Some(MY_RNC), &t, "testecf", &signed(&ecf()), false, now()).unwrap();
    relay::on_acecf(&c, "testecf", "<ACECF><RNCComprador>1</RNCComprador><eNCF>E1</eNCF><Estado>1</Estado></ACECF>", now()).unwrap();
    for sql in ["UPDATE received_ecf SET encf='x'", "DELETE FROM received_ecf", "UPDATE received_acecf SET estado='x'", "DELETE FROM received_acecf"] { assert!(c.execute(sql, []).is_err(), "{sql}"); }
    let r = one(&c, "SELECT received_at, keep_until FROM received_ecf", []).unwrap().unwrap();
    let ms = |s: String| chrono::DateTime::parse_from_rfc3339(&s).unwrap().timestamp_millis();
    assert!((ms(r.s("keep_until")) - ms(r.s("received_at"))) / 86_400_000 >= 3652);
}
#[test] fn client_handle_replies_to_ecf_and_acks_acecf() {
    let mut c = db::open_memory().unwrap(); let t = tablet_certs().signer().unwrap();
    let msg = serde_json::json!({"type": "jobs", "jobs": [
        {"id": "j1", "env": "testecf", "kind": "ecf", "xml": signed(&ecf()), "late": 0},
        {"id": "j2", "env": "testecf", "kind": "acecf", "xml": "<ACECF><eNCF>E1</eNCF><Estado>1</Estado></ACECF>"}]}).to_string();
    let out: Vec<serde_json::Value> = relay::handle(&mut c, Some(MY_RNC), &t, &msg, now()).iter().map(|s| serde_json::from_str(s).unwrap()).collect();
    assert_eq!("reply", out[0]["type"]); assert_eq!("j1", out[0]["id"]); assert!(sign::verify(out[0]["arecf"].as_str().unwrap(), now()).ok);
    assert_eq!("ack", out[1]["type"]); assert_eq!(serde_json::json!(["j2"]), out[1]["ids"]);
    assert_eq!(1, received::count_acecf(&c));
    assert!(relay::handle(&mut c, Some(MY_RNC), &t, "garbage", now()).is_empty());
}
#[test] fn urls_only_https_or_local() {
    assert!(relay::allowed_url("https://relay.example.com")); assert!(relay::allowed_url("http://10.0.2.2:8787"));
    assert!(!relay::allowed_url("http://relay.example.com")); assert_eq!("wss://a.b", relay::ws_url("https://a.b"));
}

/// "16% ITBIS (canasta básica)" switch: every line at 16% (indicador 2). E32 + RFCE + E31 + E34 pass the official XSDs
/// (Android XsdValidationTest.itbis16_e32_rfce_e31_e34_are_xsd_valid).
fn sell16(e: &mut Env, key: &str, rnc: Option<&str>, name: Option<&str>) -> String {
    let ls = cart::with_toggles(&[CartLine::new("a", "Leche", 2000, 7500, TaxClass::ItbisStandard, 1800),
        CartLine::new("b", "Yogur", 1000, 6000, TaxClass::ItbisExempt, 0).with_discount(Some(Discount::Amount(500)))], false, 1800, true, 1600);
    e.checkout(key, &ls, None, 0, rnc, name)
}
fn assert16(x: &str) {
    assert!(x.contains("<IndicadorFacturacion>2</IndicadorFacturacion>"), "{x}");
    assert!(!x.contains("<IndicadorFacturacion>1</IndicadorFacturacion>") && !x.contains("<IndicadorFacturacion>4</IndicadorFacturacion>"), "{x}");
    assert!(x.contains("<MontoGravadoI2>") && x.contains("<ITBIS2>16</ITBIS2>") && x.contains("<TotalITBIS2>"), "{x}");
    assert!(!x.contains("<MontoGravadoI1>") && !x.contains("<TotalITBIS1>"), "{x}");
}
#[test] fn itbis16_e32_rfce_e31_e34_are_xsd_valid() {
    let mut e = env(); setup_full(&e); sell16(&mut e, "k16a", None, None);
    let s31 = sell16(&mut e, "k16b", Some("131000002"), Some("ACME Dominicana SRL")); sales::refund(&mut e.c, &s31, "CASH", "devolución").unwrap();
    assert_eq!(3, e.prepare());
    let rows: Vec<Row> = query(&e.c, "SELECT * FROM e_cf_queue ORDER BY created_at", []).unwrap();
    for r in &rows { assert_eq!("SIGNED", r.s("state"), "{:?}", r.str("last_error")); }
    let by = |t: i64| rows.iter().find(|r| r.l("ecf_type") == t).unwrap();
    let x32 = by(32).s("xml_signed"); assert_valid("e32.xsd", &x32, "E32-16.xml"); assert16(&x32);
    let r32 = by(32).s("rfce_signed"); assert_valid("rfce32.xsd", &r32, "RFCE32-16.xml"); assert!(r32.contains("<MontoGravadoI2>"));
    let x31 = by(31).s("xml_signed"); assert_valid("e31.xsd", &x31, "E31-16.xml"); assert16(&x31);
    let x34 = by(34).s("xml_signed"); assert_valid("e34.xsd", &x34, "E34-16.xml"); assert16(&x34);
    // (2×75 + 60−5) = 205.00 base, 16% = 32.80
    assert!(x31.contains("<MontoGravadoI2>205.00</MontoGravadoI2>") && x31.contains("<TotalITBIS2>32.80</TotalITBIS2>"), "{x31}");
}

/// Per-line 18% / 16% / Exento in one sale: indicadores 1, 2 and 4, totals broken out by rate.
fn sell_rates(e: &mut Env, key: &str, rnc: Option<&str>, name: Option<&str>) -> String {
    let ls = [
        CartLine::new("a", "Café", 1000, 5000, TaxClass::ItbisStandard, 1800),
        CartLine::new("b", "Arroz", 1000, 4500, TaxClass::ItbisReduced, 1600),
        CartLine::new("c", "Agua", 1000, 2000, TaxClass::ItbisExempt, 0),
    ];
    e.checkout(key, &ls, None, 0, rnc, name)
}
fn assert_mixed(x: &str) {
    assert_eq!(x.matches("<IndicadorFacturacion>1</IndicadorFacturacion>").count(), 1, "{x}");
    assert_eq!(x.matches("<IndicadorFacturacion>2</IndicadorFacturacion>").count(), 1, "{x}");
    assert_eq!(x.matches("<IndicadorFacturacion>4</IndicadorFacturacion>").count(), 1, "{x}");
    assert!(x.contains("<MontoGravadoI1>50.00</MontoGravadoI1>"), "{x}");
    assert!(x.contains("<MontoGravadoI2>45.00</MontoGravadoI2>"), "{x}");
    assert!(x.contains("<MontoExento>20.00</MontoExento>"), "{x}");
    assert!(x.contains("<ITBIS1>18</ITBIS1>") && x.contains("<TotalITBIS1>9.00</TotalITBIS1>"), "{x}");
    assert!(x.contains("<ITBIS2>16</ITBIS2>") && x.contains("<TotalITBIS2>7.20</TotalITBIS2>"), "{x}");
    assert!(x.contains("<TotalITBIS>16.20</TotalITBIS>"), "{x}");
    assert!(x.contains("<MontoTotal>131.20</MontoTotal>"), "{x}");
    let mut by_name = std::collections::BTreeMap::new();
    let re = regex::Regex::new(r"<IndicadorFacturacion>(\d)</IndicadorFacturacion>\s*<NombreItem>([^<]+)</NombreItem>").unwrap();
    for c in re.captures_iter(x) { by_name.insert(c[2].to_string(), c[1].to_string()); }
    assert_eq!(by_name, std::collections::BTreeMap::from([("Café".into(), "1".into()), ("Arroz".into(), "2".into()), ("Agua".into(), "4".into())]));
}
#[test] fn mixed_cart_e32_is_xsd_valid_with_indicators_1_2_and_4() {
    let mut e = env(); setup_full(&e); sell_rates(&mut e, "mix32", None, None);
    assert_eq!(1, e.prepare());
    let x = query(&e.c, "SELECT xml_signed FROM e_cf_queue", []).unwrap()[0].s("xml_signed");
    assert_valid("e32.xsd", &x, "E32-mix.xml");
    assert!(x.contains("<TipoeCF>32</TipoeCF>"), "{x}");
    assert_mixed(&x);
}
#[test] fn mixed_cart_e31_is_xsd_valid_with_indicators_1_2_and_4() {
    let mut e = env(); setup_full(&e); sell_rates(&mut e, "mix31", Some("131000002"), Some("ACME Dominicana SRL"));
    assert_eq!(1, e.prepare());
    let x = query(&e.c, "SELECT xml_signed FROM e_cf_queue", []).unwrap()[0].s("xml_signed");
    assert_valid("e31.xsd", &x, "E31-mix.xml");
    assert!(x.contains("<TipoeCF>31</TipoeCF>"), "{x}");
    assert!(x.contains("<RNCComprador>131000002</RNCComprador>"), "{x}");
    assert_mixed(&x);
}
