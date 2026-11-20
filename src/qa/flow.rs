//! QA F08–F16 — port of QaFlowTest.kt on real SQLite (the desktop's own data layer): venta → comprobante → e-CF → reportes → cuadre →
//! devoluciones → Editar venta. Same inputs and expected numbers as the APK.
use crate::core::cart::{self, CartLine, CartTotals, Discount, TaxClass};
use crate::core::{ids, money};
use crate::data::cash::{self, CuadreResult};
use crate::data::invoices::{self, InvFilter};
use crate::data::reports::{self, periods, Grain, ReportStats};
use crate::data::rows::{one, scalar};
use crate::data::sales::{self, send_hold, VoidResult};
use crate::data::{db, repos::{self, Business, CheckoutRequest, Item, PaymentIn}};
use crate::ecf::processor::{seq, EcfProcessor};
use crate::ecf::transport::DgiiEndpoints;
use crate::print::receipt;
use chrono::{Datelike, Duration, Local, Months, NaiveDate};
use rusqlite::Connection;

pub(super) struct F { pub c: Connection, n: usize }
pub(super) fn f() -> F { ids::set_now_ms(0); F { c: db::open_memory().unwrap(), n: 0 } }
pub(super) fn ln(c: &Connection, k: &str, price: i64, qty: i64, d: Option<Discount>, open: bool) -> CartLine {
    let id = format!("it-{k}");
    if !open && repos::item(c, &id).unwrap().is_none() {
        repos::upsert_item(c, &Item { id: id.clone(), category_id: None, name: k.into(), name_en: None, kind: "PRODUCT".into(), unit: "UND".into(), price_minor: price,
            price_includes_tax: false, cost_minor: None, tax_class: TaxClass::ItbisStandard, track_stock: false, sort: 0, image: None, art: None, description: None }).unwrap();
    }
    let mut l = CartLine::new(k, k, qty, price, TaxClass::ItbisStandard, 1800).with_discount(d);
    l.item_id = (!open).then_some(id); l.is_open_amount = open; l
}
pub(super) fn t(lines: &[CartLine], itbis: bool, tip: bool, g: Option<Discount>) -> CartTotals {
    cart::totals(&cart::with_toggles(lines, itbis, 1800, false, 1600), g, if tip { 1000 } else { 0 })
}
impl F {
    fn l(&self, k: &str, price: i64) -> CartLine { ln(&self.c, k, price, 1000, None, false) }
    fn lq(&self, k: &str, price: i64, qty: i64) -> CartLine { ln(&self.c, k, price, qty, None, false) }
    pub fn sell_with(&mut self, tt: &CartTotals, pays: Vec<PaymentIn>, rnc: Option<&str>) -> String {
        let key = format!("k{}", self.n); self.n += 1;
        repos::checkout(&mut self.c, &CheckoutRequest { idempotency_key: &key, totals: tt, payments: &pays, buyer_rnc: rnc, buyer_name: rnc.map(|_| "ACME SRL"), note: None }).unwrap()
    }
    pub fn sell(&mut self, tt: &CartTotals) -> String { self.sell_m(tt, "CASH", None) }
    pub fn sell_m(&mut self, tt: &CartTotals, method: &str, rnc: Option<&str>) -> String {
        let mut p = PaymentIn::new(method, tt.total_minor()); if method == "CASH" { p.tendered_minor = Some(tt.total_minor()); }
        self.sell_with(tt, vec![p], rnc)
    }
    fn setup_dgii(&self, env: &str) {
        repos::save_business(&self.c, &Business { legal_name: "Colmado Prueba SRL".into(), trade_name: Some("Colmado Prueba".into()), rnc: "101000001".into(),
            address: Some("Calle 1".into()), phone: Some("8095550000".into()), env: env.into() }).unwrap();
        repos::set_setting(&self.c, "dgii.mode", Some("DEMO")).unwrap(); repos::set_setting(&self.c, send_hold::KEY, Some("0")).unwrap();
        for typ in [31, 32, 33, 34] { seq::add(&self.c, env, typ, 1, 1000, Some("2099-12-31"), None).unwrap(); }
    }
    fn prepare(&mut self) { EcfProcessor::simulated(crate::ecf::tests::tablet_certs()).prepare_all(&mut self.c).unwrap(); }
    fn q(&self, sale: &str, col: &str) -> Option<String> { one(&self.c, &format!("SELECT {col} v FROM e_cf_queue WHERE sale_id=?"), [sale]).unwrap().and_then(|r| r.str("v")) }
    fn receipt(&self, id: &str, es: bool) -> String {
        let lang = if es { "es" } else { "en" };
        let d = receipt::load(&self.c, id, es, &|k| crate::i18n::t(lang, k)).unwrap();
        receipt::preview(&receipt::blocks(&d, 48, es), 48)
    }
    fn stats(&self) -> ReportStats {
        let d = cash::today(&Local); let (f, to) = (periods::utc(d, &Local), periods::utc(d + Duration::days(1), &Local));
        reports::stats(&self.c, "hoy", &f, &to, &f, &f, Grain::Hour).unwrap()
    }
    fn cuadre(&self) -> cash::View { cash::cuadre(&self.c, &Local).unwrap() }
    fn expected(&self) -> i64 { cash::expected_of(&self.c, &cash::current(&self.c).unwrap()).unwrap() }
}
fn re(txt: &str, pat: &str) -> bool { regex_lite(txt, pat) }
/// Tiny "label  +amount" matcher (same intent as the APK's Regex("Label +amount")) without pulling a regex crate.
fn regex_lite(txt: &str, pat: &str) -> bool {
    let (label, amount) = pat.split_once(" +").unwrap();
    txt.lines().any(|l| l.trim_start().starts_with(label) && l[l.find(label).unwrap() + label.len()..].starts_with(' ') && l.trim_end().ends_with(amount))
}

// ---- F08 Venta guardada
#[test] fn f08_1_sale_rows_store_toggles_exactly() {
    let mut f = f(); let tt = t(&[f.l("a", 15000)], true, true, None); let id = f.sell(&tt);
    let s = sales::sale(&f.c, &id).unwrap().unwrap();
    assert_eq!((s.l("subtotal_minor"), s.l("itbis_minor"), s.l("total_minor"), s.l("tip_minor")), (15000, 2700, 17700, 1500));
    assert_eq!(sales::payments(&f.c, &id).unwrap().iter().map(|p| p.l("amount_minor")).sum::<i64>(), 19200);
    assert_eq!(sales::lines(&f.c, &id).unwrap()[0].l("unit_price_minor"), 15000);
}
#[test] fn f08_2_payments_must_equal_total_and_checkout_is_idempotent() {
    let mut f = f(); let tt = t(&[f.l("a", 10000)], true, false, None);
    assert!(repos::checkout(&mut f.c, &CheckoutRequest { idempotency_key: "x", totals: &tt, payments: &[PaymentIn::new("CASH", 100)], buyer_rnc: None, buyer_name: None, note: None }).is_err());
    let p = [PaymentIn::new("CASH", tt.total_minor())];
    let a = repos::checkout(&mut f.c, &CheckoutRequest { idempotency_key: "same", totals: &tt, payments: &p, buyer_rnc: None, buyer_name: None, note: None }).unwrap();
    let b = repos::checkout(&mut f.c, &CheckoutRequest { idempotency_key: "same", totals: &tt, payments: &p, buyer_rnc: None, buyer_name: None, note: None }).unwrap();
    assert_eq!(a, b); assert_eq!(scalar(&f.c, "SELECT COUNT(*) FROM sales", []).unwrap(), 1);
}
#[test] fn f08_3_split_payment_cash_and_card_and_change() {
    let mut f = f(); let tt = t(&[f.l("a", 10000)], true, false, None);
    let mut cashp = PaymentIn::new("CASH", 5000); cashp.tendered_minor = Some(5000);
    let mut card = PaymentIn::new("CARD", 6800); card.reference = Some("1234".into());
    let id = f.sell_with(&tt, vec![cashp, card], None);
    let m: std::collections::BTreeMap<String, i64> = sales::payments(&f.c, &id).unwrap().iter().map(|p| (p.s("method"), p.l("amount_minor"))).collect();
    assert_eq!(m, [("CARD".to_string(), 6800), ("CASH".to_string(), 5000)].into_iter().collect());
    let mut c2 = PaymentIn::new("CASH", 11800); c2.tendered_minor = Some(20000);
    let id2 = f.sell_with(&tt, vec![c2], None);
    assert_eq!(sales::payments(&f.c, &id2).unwrap()[0].l("change_minor"), 8200);
    assert_eq!(f.expected(), 5000 + 11800, "only cash applied goes to the drawer");
}
#[test] fn f08_4_rnc_makes_credito_fiscal_31_else_consumo_32() {
    let mut f = f(); let a = t(&[f.l("a", 100)], true, false, None);
    let x = f.sell_m(&a, "CASH", Some("131000002")); let y = f.sell(&a);
    assert_eq!(sales::sale(&f.c, &x).unwrap().unwrap().l("ecf_type"), 31); assert_eq!(sales::sale(&f.c, &y).unwrap().unwrap().l("ecf_type"), 32);
}

// ---- F09 Comprobante
#[test] fn f09_1_receipt_order_lines_subtotal_itbis_propina_total() {
    let mut f = f(); let tt = t(&[f.lq("Pizza", 50000, 2000), f.l("Agua", 10000)], true, true, None); let id = f.sell(&tt);
    let txt = f.receipt(&id, true);
    let idx: Vec<usize> = ["Pizza", "Agua", "Subtotal sin ITBIS", "ITBIS", "Propina legal 10%", "TOTAL"].iter().map(|s| txt.find(s).unwrap_or(usize::MAX)).collect();
    assert!(idx.iter().all(|i| *i != usize::MAX) && idx.windows(2).all(|w| w[0] <= w[1]), "{txt}");
    for s in ["1,000.00", "1,100.00", "198.00", "110.00", "RD$1,408.00"] { assert!(txt.contains(s), "{s}\n{txt}"); }
}
#[test] fn f09_2_receipt_lines_add_up_to_subtotal_with_discount() {
    let mut f = f(); let tt = t(&[f.l("Pizza", 10000)], true, true, Some(Discount::Percent(1000))); let id = f.sell(&tt);
    let txt = f.receipt(&id, true);
    assert!(txt.lines().any(|l| l.starts_with("1 Pizza") && l.trim_end().ends_with("100.00")), "{txt}");
    for p in ["Descuento +-10.00", "Subtotal sin ITBIS +90.00", "ITBIS 18% +16.20", "Propina legal 10% +9.00"] { assert!(re(&txt, p), "{p}\n{txt}"); }
    assert!(txt.contains("RD$115.20")); assert!(txt.find("Descuento").unwrap() < txt.find("Subtotal sin ITBIS").unwrap());
}
#[test] fn f09_3_receipt_itbis_off_shows_zero_itbis_and_no_tip_line_when_off() {
    let mut f = f(); let tt = t(&[f.l("Pan", 1000)], false, false, None); let id = f.sell(&tt);
    let txt = f.receipt(&id, true);
    assert!(txt.lines().any(|l| l.trim_start().starts_with("ITBIS") && l.trim_end().ends_with(" 0.00")), "{txt}"); assert!(!txt.contains("Propina")); assert!(txt.contains("RD$10.00"));
}
#[test] fn f09_4_receipt_in_english_has_no_spanish_labels() {
    let mut f = f(); let tt = t(&[f.l("Bread", 1000)], true, true, Some(Discount::Amount(100))); let id = f.sell(&tt);
    let txt = f.receipt(&id, false);
    for s in ["Subtotal before ITBIS", "Service charge 10%", "Discount"] { assert!(txt.contains(s), "{s}\n{txt}"); }
    for s in ["sin ITBIS", "Propina", "Gracias"] { assert!(!txt.contains(s), "{s}\n{txt}"); }
}
#[test] fn f09_5_refund_receipt_is_negative_and_adds_up() {
    let mut f = f(); let tt = t(&[f.l("Pizza", 10000)], true, true, None); let id = f.sell(&tt);
    let r = sales::refund(&mut f.c, &id, "CASH", "r1").unwrap(); let txt = f.receipt(&r, true);
    assert!(re(&txt, "Subtotal sin ITBIS +-100.00"), "{txt}"); assert!(txt.contains("RD$-128.00"), "{txt}");
}

// ---- F10 e-CF
#[test] fn f10_1_ecf_per_environment_and_qr_points_to_the_same_environment() {
    for env in ["TESTECF", "CERTECF", "ECF"] {
        let mut f = f(); f.setup_dgii(env);
        let tt = t(&[ln(&f.c, "a", 30_000_000, 1000, None, true)], true, false, None);
        let id = f.sell_m(&tt, "CARD", Some("131000002")); f.prepare();
        assert_eq!(f.q(&id, "state").as_deref(), Some("SIGNED"), "{:?}", f.q(&id, "last_error")); assert_eq!(f.q(&id, "environment").as_deref(), Some(env));
        let qr = f.q(&id, "qr_url").unwrap(); assert!(qr.contains(&format!("/{}/", DgiiEndpoints::env_path(env))), "{qr}");
        assert!(DgiiEndpoints::defaults(env).recepcion.contains(&format!("/{}/", DgiiEndpoints::env_path(env))));
    }
}
#[test] fn f10_2_small_consumo_goes_as_rfce_big_as_full_ecf() {
    let mut f = f(); f.setup_dgii("TESTECF");
    let (a, b) = (t(&[f.l("a", 10000)], true, false, None), t(&[f.l("b", 30_000_000)], true, false, None));
    let small = f.sell(&a); let big = f.sell(&b);
    assert_eq!(f.q(&small, "submission_kind").as_deref(), Some("RFCE")); assert_eq!(f.q(&big, "submission_kind").as_deref(), Some("ECF"));
}
#[test] fn f10_3_open_amount_and_discount_xml_totals_match_the_sale() {
    let mut f = f(); f.setup_dgii("TESTECF");
    let tt = t(&[f.lq("Café", 5000, 2000), ln(&f.c, "Otro", 2550, 1000, None, true)], true, true, Some(Discount::Amount(550)));
    let id = f.sell_m(&tt, "CASH", Some("131000002")); f.prepare();
    let x = f.q(&id, "xml_signed").unwrap();
    assert!(x.contains(&format!("<MontoTotal>{}</MontoTotal>", money::xml(tt.total_minor()))), "{x}");
    assert!(x.contains(&format!("<TotalITBIS>{}</TotalITBIS>", money::xml(tt.itbis_minor()))));
}
#[test] fn f10_4_credit_note_references_the_invoice_and_includes_tip() {
    let mut f = f(); f.setup_dgii("TESTECF");
    let tt = t(&[f.l("a", 10000)], true, true, None); let id = f.sell_m(&tt, "CASH", Some("131000002")); f.prepare();
    let r = sales::refund(&mut f.c, &id, "CASH", "nc").unwrap(); f.prepare();
    assert_eq!(f.q(&r, "ecf_type").as_deref(), Some("34")); assert_eq!(f.q(&r, "state").as_deref(), Some("SIGNED"));
    let x = f.q(&r, "xml_signed").unwrap(); let orig = f.q(&id, "encf").unwrap();
    for s in [format!("<NCFModificado>{orig}</NCFModificado>"), "<CodigoModificacion>1</CodigoModificacion>".into(), "<MontoTotal>128.00</MontoTotal>".into()] { assert!(x.contains(&s), "{s}"); }
}
#[test] fn f10_5_without_setup_sales_wait_in_pending_setup() {
    let mut f = f(); let tt = t(&[f.l("a", 100)], true, false, None); let id = f.sell(&tt); f.prepare();
    assert_eq!(f.q(&id, "state").as_deref(), Some("PENDING_SETUP"));
}

// ---- F11 Secuencias
#[test] fn f11_1_sequence_validation_and_gapless_allocation() {
    let f = f();
    assert!(seq::add(&f.c, "TESTECF", 99, 1, 10, None, None).is_err());
    assert!(seq::add(&f.c, "TESTECF", 31, 1, 10, None, None).is_err());        // E31 needs vencimiento
    assert!(seq::add(&f.c, "TESTECF", 32, 10, 1, None, None).is_err());
    assert!(seq::add(&f.c, "TESTECF", 32, 1, 2, Some("31-12-2099"), None).is_ok());
    assert!(seq::add(&f.c, "TESTECF", 32, 2, 5, None, None).is_err());        // overlap
    assert_eq!(seq::allocate(&f.c, "TESTECF", 32, None).unwrap().as_deref(), Some("E320000000001"));
    assert_eq!(seq::allocate(&f.c, "TESTECF", 32, None).unwrap().as_deref(), Some("E320000000002"));
    assert_eq!(seq::allocate(&f.c, "TESTECF", 32, None).unwrap(), None);
    assert_eq!(seq::list(&f.c, "TESTECF")[0].s("expires_on"), "2099-12-31");
}
#[test] fn f11_2_environments_have_separate_sequences() {
    let f = f(); seq::add(&f.c, "TESTECF", 32, 1, 5, None, None).unwrap();
    assert!(!seq::has_usable(&f.c, "ECF", 32)); assert!(seq::has_usable(&f.c, "TESTECF", 32));
}

// ---- F12 Devoluciones
#[test] fn f12_1_refund_returns_tip_and_itbis_and_cash() {
    let mut f = f(); let tt = t(&[f.l("a", 10000)], true, true, None); let id = f.sell(&tt);
    let r = sales::refund(&mut f.c, &id, "CASH", "r").unwrap(); let s = sales::sale(&f.c, &r).unwrap().unwrap();
    assert_eq!((s.l("total_minor"), s.l("tip_minor"), s.l("itbis_minor")), (-11800, -1000, -1800));
    assert_eq!(f.expected(), 0);
    assert!(sales::refund(&mut f.c, &id, "CASH", "r2").is_err());   // only once
}
#[test] fn f12_2_refund_shows_in_cuadre_and_subtracts_in_reports() {
    let mut f = f(); let a = t(&[f.l("a", 10000)], true, true, None); let b = t(&[f.l("b", 5000)], true, false, None);
    let id = f.sell(&a); f.sell(&b); sales::refund(&mut f.c, &id, "CASH", "r").unwrap();
    let v = f.cuadre();
    assert_eq!((v.sales_total, v.refunds_total(), v.net_total(), v.drawer.expected()), (12800 + 5900, 12800, 5900, 5900)); assert_eq!(v.tip, 0);
    let s = f.stats(); assert_eq!((s.total_minor, s.tip_minor, s.top.len()), (5900, 0, 1));
}
#[test] fn f12_3_refund_by_card_does_not_touch_the_drawer() {
    let mut f = f(); let tt = t(&[f.l("a", 10000)], true, false, None); let id = f.sell_m(&tt, "CARD", None);
    sales::refund(&mut f.c, &id, "CARD", "r").unwrap(); assert_eq!(f.cuadre().drawer.expected(), 0);
}

// ---- F13 Borrar / Editar
#[test] fn f13_1_void_in_window_vanishes_from_reports_cuadre_and_top() {
    let mut f = f(); f.setup_dgii("TESTECF"); repos::set_setting(&f.c, send_hold::KEY, Some("30")).unwrap();
    let tt = t(&[f.l("a", 10000)], true, true, None); let id = f.sell(&tt);
    assert_eq!(sales::void_in_window(&mut f.c, &id, "v1").unwrap(), VoidResult::Deleted);
    let v = f.cuadre(); assert_eq!((v.sales_total, v.drawer.expected(), v.tip), (0, 0, 0)); assert!(v.refunds.is_empty());
    let s = f.stats(); assert_eq!(s.total_minor, 0); assert!(s.top.is_empty()); assert_eq!(s.base.tickets, 0);
}
#[test] fn f13_2_edit_rebuild_is_exact_to_the_centavo() {
    let mut f = f();
    let tt = t(&[f.lq("a", 3333, 3000), f.lq("b", 1001, 7000), f.lq("c", 4500, 1234)], true, true, Some(Discount::Percent(1000)));
    let id = f.sell(&tt);
    let again = cart::totals(&cart::with_toggles(&sales::edit_cart(&sales::lines(&f.c, &id).unwrap()), true, 1800, false, 1600), None, 1000);
    assert_eq!((tt.taxable_minor(), tt.itbis_minor(), tt.tip_minor, tt.total_minor()), (again.taxable_minor(), again.itbis_minor(), again.tip_minor, again.total_minor()));
    assert_eq!(tt.lines.iter().map(|l| l.net_minor).collect::<Vec<_>>(), again.lines.iter().map(|l| l.net_minor).collect::<Vec<_>>());
}
#[test] fn f13_3_edit_rebuild_without_discount_keeps_unit_price() {
    let mut f = f(); let tt = t(&[f.lq("a", 3333, 3000)], true, false, None); let id = f.sell(&tt);
    assert_eq!(sales::edit_cart(&sales::lines(&f.c, &id).unwrap())[0].unit_price_minor, 3333);
}
#[test] fn f13_4_not_correctable_after_send_or_refund() {
    let mut f = f(); f.setup_dgii("TESTECF"); repos::set_setting(&f.c, send_hold::KEY, Some("30")).unwrap();
    let tt = t(&[f.l("a", 10000)], true, false, None); let id = f.sell(&tt);
    assert!(sales::correctable(&f.c, &id).unwrap()); sales::refund(&mut f.c, &id, "CASH", "r").unwrap(); assert!(!sales::correctable(&f.c, &id).unwrap());
    assert_eq!(sales::void_in_window(&mut f.c, &id, "v").unwrap(), VoidResult::AlreadySent);
}

// ---- F14 Reportes y Más vendidos
#[test] fn f14_1_report_total_excludes_tip_and_shows_it_apart() {
    let mut f = f(); let a = t(&[f.l("a", 10000)], true, true, None); let b = t(&[f.l("b", 10000)], false, false, None); f.sell(&a); f.sell(&b);
    let s = f.stats();
    assert_eq!((s.total_minor, s.tip_minor, s.base.itbis_minor, s.base.tickets), (11800 + 10000, 1000, 1800, 2));
    assert_eq!(s.base.payment_mix.iter().map(|p| p.1).sum::<i64>(), 11800 + 1000 + 10000, "payment mix includes the propina (money received)");
}
#[test] fn f14_2_top_sellers_for_every_period_grain() {
    let mut f = f(); let today = cash::today(&Local);
    for d in (0..=40i64).step_by(5) {
        let at = (today - Duration::days(d)).and_hms_opt(12, 0, 0).unwrap().and_local_timezone(Local).earliest().unwrap().timestamp_millis();
        ids::set_now_ms(at); let tt = t(&[f.lq("Café", 5000, 1000 + d * 1000)], true, false, None); f.sell(&tt);
    }
    ids::set_now_ms(0);
    let year = (today - Months::new(11)).with_day(1).unwrap();
    for (from, grain) in [(today, Grain::Hour), (today - Duration::days(6), Grain::Day), (today.with_day(1).unwrap(), Grain::Day), (year, Grain::Month)] {
        let (fu, tu) = (periods::utc(from, &Local), periods::utc(today + Duration::days(1), &Local));
        let s = reports::stats(&f.c, "p", &fu, &tu, &fu, &fu, grain).unwrap();
        assert_eq!(s.top.len(), 1); assert_eq!(s.top[0].net_minor, s.base.net_minor);
        for b in &s.series { match grain { Grain::Hour => assert_eq!(b.key.len(), 2), Grain::Day => { NaiveDate::parse_from_str(&b.key, "%Y-%m-%d").unwrap(); }, Grain::Month => assert_eq!(b.key.len(), 7) } }
        assert_eq!(s.total_minor, s.series.iter().map(|b| b.total_minor).sum::<i64>());
    }
}
#[test] fn f14_3_top_sellers_merge_same_product_and_order_by_amount() {
    let mut f = f(); let a = t(&[f.lq("Café", 5000, 3000)], true, false, None); let b = t(&[f.lq("Pan", 1000, 10000), f.l("Café", 5000)], true, false, None);
    f.sell(&a); f.sell(&b);
    let top = f.stats().top;
    assert_eq!(top.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Café", "Pan"]); assert_eq!((top[0].qty_milli, top[0].net_minor), (4000, 20000));
}
#[test] fn f14_4_previous_period_comparison() {
    let z = chrono::FixedOffset::west_opt(4 * 3600).unwrap();   // America/Santo_Domingo (no DST)
    let now = chrono::DateTime::parse_from_rfc3339("2026-11-10T12:00:00Z").unwrap().timestamp_millis();
    let (p1, p2) = periods::previous(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(), NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), now, &z, true);
    assert!(p1.starts_with("2026-10-01"), "{p1}"); assert!(p2.as_str() < "2026-10-11", "{p2}");
}
#[test] fn f14_5_monthly_analytics_matches_report() {
    // Android has a separate monthly analytics repo; on desktop the same numbers come from Reportes › Este mes (one code path).
    let mut f = f(); let tt = t(&[f.l("a", 10000)], true, true, None); f.sell(&tt);
    let today = cash::today(&Local); let (fu, tu) = (periods::utc(today.with_day(1).unwrap(), &Local), periods::utc(today + Duration::days(1), &Local));
    let ms = reports::stats(&f.c, "mes", &fu, &tu, &fu, &fu, Grain::Day).unwrap().base;
    assert_eq!((ms.tickets, ms.net_minor, ms.itbis_minor), (1, 10000, 1800));
}

// ---- F15 Cuadre
#[test] fn f15_1_open_with_float_sell_cash_and_close_exact() {
    let mut f = f(); cash::open_with(&mut f.c, 100_000, &Local).unwrap();
    let tt = t(&[f.l("a", 10000)], true, true, None); f.sell(&tt);
    let v = f.cuadre(); assert_eq!(v.active_step(), 3);
    assert_eq!((v.drawer.expected(), v.tip, v.tip_cash), (100_000 + 12800, 1000, 1000));
    assert_eq!(cash::close(&mut f.c, 112_800, None).unwrap().discrepancy, 0); assert!(f.cuadre().is_closed());
}
#[test] fn f15_2_short_and_over() {
    let mut f = f(); let tt = t(&[f.l("a", 10000)], true, false, None); f.sell(&tt);
    assert_eq!(cash::result(cash::close(&mut f.c, 11000, None).unwrap().discrepancy), CuadreResult::Short);
    assert_eq!(cash::result(cash::difference(500, 0)), CuadreResult::Over);
}
#[test] fn f15_3_tip_cash_share_for_split_payment() {
    let mut f = f(); let tt = t(&[f.l("a", 10000)], true, true, None);
    let mut c = PaymentIn::new("CASH", 6400); c.tendered_minor = Some(6400);
    f.sell_with(&tt, vec![c, PaymentIn::new("CARD", 6400)], None);
    let v = f.cuadre(); assert_eq!((v.tip, v.tip_cash, v.drawer.expected()), (1000, 500, 6400));
}

// ---- F16 Facturas
#[test] fn f16_1_invoice_list_summary_and_search() {
    let mut f = f(); let a = t(&[f.l("a", 10000)], true, true, None); let b = t(&[f.l("b", 5000)], false, false, None);
    let id = f.sell_m(&a, "CASH", Some("131000002")); f.sell(&b);
    let (fr, to) = invoices::range::today(cash::today(&Local), &Local);
    let all = invoices::page(&f.c, &InvFilter::new(&fr, &to), 60, 0).unwrap(); assert_eq!(all.len(), 2);
    assert_eq!(all.iter().find(|r| r.sale_id == id).unwrap().total_minor, 12800);
    let sum = invoices::summary(&f.c, &InvFilter::new(&fr, &to)).unwrap();
    assert_eq!((sum.sold_minor, sum.itbis18_minor, sum.exempt_minor), (11800 + 5000, 1800, 5000));
    assert_eq!(invoices::page(&f.c, &InvFilter::new(&fr, &to).search("131000002"), 60, 0).unwrap().len(), 1);
    assert_eq!(invoices::page(&f.c, &InvFilter::new(&fr, &to).search("128.00"), 60, 0).unwrap().len(), 1);
    assert_eq!(invoices::page(&f.c, &InvFilter::new(&fr, &to).types(&[31]), 60, 0).unwrap().len(), 1);
}
