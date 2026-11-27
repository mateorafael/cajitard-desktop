//! QA on the desktop `App` (the twin of Android's AppVm): QaVmTest v01–v18 (non-UI), QaMiscTest m1–m12, QaI18nTest i1–i5,
//! QaR21Test r01–r11, QaR22Test/QaR22JdbcTest d01–d05. Same scenarios and numbers as the APK.
use crate::app::App;
use crate::core::cart::{Discount, TaxClass};
use crate::core::{ids, money};
use crate::data::rows::{one, scalar};
use crate::data::sales::{self, send_hold, VoidResult};
use crate::data::{cash, db, repos::{self, Business, CheckoutRequest, Item, PaymentIn}};
use crate::data::reports::{self, Grain};
use crate::ecf::processor::{seq, EcfProcessor};
use crate::{i18n, sub, update};
use std::path::PathBuf;

fn dir() -> PathBuf { std::env::temp_dir().join(format!("cajitard-qa-{}-{}", std::process::id(), ids::uuid_v7())) }
fn vm() -> App { ids::set_now_ms(0); let mut a = App::with_conn(db::open_memory().unwrap(), &dir()).unwrap(); repos::load_demo(&mut a.conn).unwrap(); a.reload().unwrap(); a }
/// File-backed app, so "restart" = open the same folder again.
fn vm_at(d: &std::path::Path, fresh: bool) -> App { let mut a = App::open(d).unwrap(); if fresh { repos::load_demo(&mut a.conn).unwrap(); a.reload().unwrap(); } a }
fn item(a: &App, n: &str) -> String { a.items.iter().find(|i| i.name == n).unwrap().id.clone() }
fn add(a: &mut App, n: &str) { let id = item(a, n); a.add_item(&id, 1000); }
fn tax(a: &mut App, tc: TaxClass) {
    let keys: Vec<_> = a.cart.iter().map(|l| l.key.clone()).collect();
    for k in keys { a.set_line_tax(&k, tc); }
}
fn sales_n(a: &App) -> i64 { scalar(&a.conn, "SELECT COUNT(*) FROM sales WHERE kind='SALE'", []).unwrap() }
/// Cobrar exactly like the Checkout screen: Efectivo, "monto exacto", Cobrar.
fn pay(a: &mut App) -> String {
    if a.cart.iter().any(|l| !l.tax_chosen) { tax(a, TaxClass::ItbisStandard); }
    a.start_checkout(); a.quick(0); let id = a.finish().unwrap(); a.home(); id
}
fn last_id(a: &App) -> String { sales::recent(&a.conn, 1).unwrap()[0].s("id") }
fn all_time(a: &App) -> reports::ReportStats {
    reports::stats(&a.conn, "x", "2000-01-01T00:00:00Z", "2100-01-01T00:00:00Z", "2000-01-01T00:00:00Z", "2000-01-01T00:00:00Z", Grain::Month).unwrap()
}
fn receipt(a: &App, id: &str, es: bool, cols: usize) -> String {
    let lang = if es { "es" } else { "en" };
    let d = crate::print::receipt::load(&a.conn, id, es, &|k| i18n::t(lang, k)).unwrap();
    crate::print::receipt::preview(&crate::print::receipt::blocks(&d, cols, es), cols)
}
fn view_json(state: &str, period_end: Option<i64>, grace: Option<i64>) -> String {
    serde_json::json!({"rnc": "131234567", "name": "Colmado", "state": state, "period_end": period_end, "grace_ends": grace, "enforce": true,
        "payments_available": true, "can_manage": false, "grace_days": 5, "offline_days": 7, "prices": {"monthly": {"amount_cents": 100000}, "currency": "dop"}}).to_string()
}
const NOW: i64 = 1_800_000_000_000; const D: i64 = 86_400_000;

// ---- F04 switches
#[test] fn v01_line_tax_updates_total_at_once_and_blocks_until_chosen() {
    let d = dir(); let mut a = vm_at(&d, true); add(&mut a, "Café"); // RD$50 sin ITBIS, sin tasa todavía
    assert!(!a.cart[0].tax_chosen); assert!(!a.can_charge()); assert_eq!(a.totals().total_minor(), 5000);
    tax(&mut a, TaxClass::ItbisStandard); assert!(a.can_charge()); assert_eq!(a.totals().total_minor(), 5900);
    tax(&mut a, TaxClass::ItbisExempt); assert_eq!(a.totals().total_minor(), 5000); assert_eq!(a.totals().exempt_minor, 5000);
    a.set_tip(true).unwrap(); assert_eq!(a.totals().total_minor(), 5500);
    tax(&mut a, TaxClass::ItbisStandard); assert_eq!(a.totals().total_minor(), 6400);
    drop(a);
    let again = vm_at(&d, false); assert!(again.tip_on, "propina choice survives a restart");
}
#[test] fn v02_para_llevar_waives_tip_for_one_sale_only() {
    let mut a = vm(); a.set_tip(true).unwrap(); add(&mut a, "Café"); a.tip_waived = true;   // "Para llevar"
    assert_eq!(a.totals().tip_minor, 0); pay(&mut a);
    assert!(!a.tip_waived); add(&mut a, "Café"); assert_eq!(a.totals().tip_minor, 500);
}
#[test] fn v03_open_amount_gets_itbis_on_top_and_ignores_old_included_flag() {
    let mut a = vm(); a.add_open_amount(10000, "Otro monto");
    assert!(!a.cart[0].tax_chosen); assert_eq!(a.totals().total_minor(), 10000); assert!(!a.cart[0].price_includes_tax);
    tax(&mut a, TaxClass::ItbisStandard); assert_eq!(a.totals().total_minor(), 11800);
    tax(&mut a, TaxClass::ItbisExempt); assert_eq!(a.totals().total_minor(), 10000);
}
#[test] fn v04_same_product_merges_and_qty_zero_removes() {
    let mut a = vm(); let c = item(&a, "Café"); a.add_item(&c, 1000); a.add_item(&c, 1000);
    assert_eq!(a.cart.len(), 1); assert_eq!(a.count_of(&c), 2);
    let k = a.cart[0].key.clone(); a.set_qty(&k, 0); assert!(a.cart.is_empty());
    let rice = item(&a, "Arroz (lb)"); a.add_item(&rice, 1500); a.add_item(&rice, 500); assert_eq!(a.cart.len(), 2, "bulk items never merge");
}
#[test] fn v05_line_discount_on_vm() {
    // Through the same LineDialog path the cart row uses (Descuento 10 %, OK).
    let mut a = vm(); add(&mut a, "Café"); tax(&mut a, TaxClass::ItbisStandard); let key = a.cart[0].key.clone();
    a.apply_line_edit(&crate::app::ops::LineEdit { key, qty: "1".into(), disc: "10".into(), pct: true, field: 1 });
    assert_eq!(a.cart[0].discount, Some(Discount::Percent(1000)));
    assert_eq!(a.totals().shown_discount_minor(), 500); assert_eq!(a.totals().total_minor(), money::pct(4500, 1800) + 4500);
}

// ---- F13 Editar venta × switches
#[test] fn v06_edit_sale_keeps_that_sale_line_tax() {
    let mut a = vm(); repos::set_setting(&a.conn, send_hold::KEY, Some("30")).unwrap();
    add(&mut a, "Café"); tax(&mut a, TaxClass::ItbisExempt); pay(&mut a); let id = last_id(&a);
    a.edit_sale(&id).unwrap(); assert!(a.ops.replacing.is_some());
    assert_eq!(a.cart[0].tax_class, TaxClass::ItbisExempt, "editing keeps the original line rate");
    assert!(a.cart[0].tax_chosen);
    tax(&mut a, TaxClass::ItbisStandard); assert_eq!(a.cart[0].tax_class, TaxClass::ItbisStandard);
    a.cancel_edit(); assert!(a.cart.is_empty());
    a.edit_sale(&id).unwrap(); assert_eq!(a.cart[0].tax_class, TaxClass::ItbisExempt);
    pay(&mut a); assert!(a.ops.replacing.is_none()); assert!(a.cart.is_empty());
    assert_eq!(scalar(&a.conn, "SELECT COUNT(*) FROM sales s WHERE kind='SALE' AND id NOT IN (SELECT original_sale_id FROM sales WHERE kind='VOID' AND original_sale_id IS NOT NULL)", []).unwrap(), 1,
        "the corrected sale replaced the old one");
}
#[test] fn v07_edit_keeps_total_to_the_centavo() {
    let mut a = vm(); repos::set_setting(&a.conn, send_hold::KEY, Some("30")).unwrap();
    let c = item(&a, "Café"); a.add_item(&c, 3000); tax(&mut a, TaxClass::ItbisStandard); a.global = Some(Discount::Percent(1000));
    let before = a.totals().total_minor(); pay(&mut a); let id = last_id(&a);
    a.edit_sale(&id).unwrap(); assert_eq!(a.totals().total_minor(), before);
}
#[test] fn v08_edit_when_the_sale_was_sent_meanwhile_charges_nothing() {
    let mut a = vm(); repos::set_setting(&a.conn, send_hold::KEY, Some("30")).unwrap();
    add(&mut a, "Café"); pay(&mut a); let id = last_id(&a);
    a.edit_sale(&id).unwrap(); assert!(a.ops.replacing.is_some());
    a.conn.execute("UPDATE e_cf_queue SET state='SUBMITTED', attempts=1 WHERE sale_id=?", [&id]).unwrap();   // the worker sent it
    a.start_checkout(); a.quick(0); assert!(a.finish().is_err());
    assert_eq!(sales_n(&a), 1); assert_eq!(a.toast, a.t("hold_too_late")); assert!(a.ops.replacing.is_none()); assert!(a.cart.is_empty());
}
#[test] fn v09_edit_refused_after_sent() {
    let mut a = vm(); add(&mut a, "Café"); pay(&mut a); let id = last_id(&a);
    a.conn.execute("UPDATE e_cf_queue SET state='ACCEPTED', attempts=1 WHERE sale_id=?", [&id]).unwrap();
    a.toast.clear(); a.edit_sale(&id).unwrap(); assert_eq!(a.toast, a.t("hold_too_late")); assert!(a.ops.replacing.is_none());
}

// ---- F21 Suscripción × features
#[test] fn v10_blocked_stops_new_sale_but_not_void_refund_cuadre_reports() {
    let mut a = vm(); repos::set_setting(&a.conn, send_hold::KEY, Some("30")).unwrap();
    add(&mut a, "Café"); let x = pay(&mut a); add(&mut a, "Pan"); let y = pay(&mut a);
    ids::set_now_ms(NOW + 30 * D); sub::save_ok(&a.conn, &view_json("expired", Some(NOW), Some(NOW + 5 * D)), NOW + 29 * D); a.sub_load();
    assert!(a.sub_gate().blocked);
    add(&mut a, "Café"); tax(&mut a, TaxClass::ItbisStandard); a.start_checkout(); assert_eq!(a.screen, "subblock");
    a.screen = "checkout".into(); assert!(a.finish().is_err()); assert_eq!(sales_n(&a), 2);
    a.clear_cart();
    assert_eq!(sales::void_in_window(&mut a.conn, &x, "void-a").unwrap(), VoidResult::Deleted);
    assert_eq!(a.refund_sale(&y), a.t("refund_done"));
    assert!(a.cuadre_view().is_ok()); all_time(&a);
    ids::set_now_ms(0);
}
#[test] fn v11_grace_countdown_5_to_0_then_block() {
    let v = sub::SubView::parse(&view_json("expired", Some(NOW), Some(NOW + 5 * D))).unwrap();
    let g = |now: i64| sub::gate(Some(&v), Some(NOW), now, now);
    assert_eq!(sub::days_left(g(NOW).remaining_ms), 5);
    assert_eq!(sub::days_left(g(NOW + 3 * D).remaining_ms), 2);
    assert_eq!(sub::days_left(g(NOW + 4 * D).remaining_ms), 1);
    assert!(g(NOW + 4 * D + 1).warn); assert!(!g(NOW + 4 * D + 1).blocked);
    assert!(g(NOW + 5 * D).blocked);
    let free = sub::SubView::parse(&view_json("free", None, None)).unwrap();
    assert!(!sub::gate(Some(&free), Some(NOW), NOW + 400 * D, NOW + 400 * D).blocked, "free forever never blocks");
    assert!(sub::gate(Some(&v), Some(NOW), NOW + 6 * D, NOW).blocked, "setting the clock back does not extend the grace");
    let a = vm(); assert!(!a.sub_gate().blocked);   // never checked → open
}
// ---- F22 Idioma
#[test] fn v15_language_switch_persists_and_translates() {
    let d = dir(); let mut a = vm_at(&d, true); assert_eq!(a.t("menu"), "Opciones"); a.set_lang("en");
    assert_eq!(a.t("menu"), "Options"); drop(a); assert_eq!(vm_at(&d, false).lang, "en");
}
#[test] fn v16_receipt_from_db_follows_language() {
    let mut a = vm(); a.set_tip(true).unwrap(); add(&mut a, "Café"); let id = pay(&mut a);
    let (es, en) = (receipt(&a, &id, true, 32), receipt(&a, &id, false, 32));
    assert!(es.contains("Subtotal sin ITBIS") && es.contains("Propina legal 10%") && es.contains("Efectivo"), "{es}");
    assert!(en.contains("Subtotal before ITBIS") && en.contains("Service charge 10%") && en.contains("Cash"), "{en}");
}
// ---- F23 Actualizaciones
#[test] fn v17_update_refused_while_a_sale_is_open() {
    // Desktop: the downloaded installer is kept and NOT run while a sale is open ("Termina la venta…"), and the prompt is hidden.
    let mut a = vm();
    let e = update::Entry { version_name: "9.9.9".into(), url: "https://x/a.dmg".into(), sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(), size: 3, notes: String::new() };
    a.upd_found(e.clone()); add(&mut a, "Café"); assert!(!a.upd_visible());
    let f = dir(); std::fs::create_dir_all(&f).unwrap(); let p = f.join("y.dmg"); std::fs::write(&p, b"abc").unwrap();
    a.upd_downloaded(Ok(p.clone()), e);
    assert_eq!(a.ops.upd.err, Some("upd_finish_sale")); assert_eq!(a.ops.upd.ready, Some(p)); assert!(a.update.is_some());
}
// ---- F02 Carpetas
#[test] fn v18_delete_folder_keeps_products_at_top_level() {
    let mut a = vm(); let cat = a.cats[0].id.clone(); let n = a.items_in(&cat).len(); assert!(n > 0);
    let loose = a.loose_items().len();
    a.edit_folder(&cat); a.delete_folder().unwrap();
    assert!(a.cats.iter().all(|c| c.id != cat)); assert_eq!(a.loose_items().len(), loose + n); assert_eq!(a.items.len(), 6);
}

// ---- QaMiscTest
fn tracked(c: &rusqlite::Connection, id: &str) {
    repos::upsert_item(c, &Item { id: id.into(), category_id: None, name: id.into(), name_en: None, kind: "PRODUCT".into(), unit: "UND".into(), price_minor: 5000,
        price_includes_tax: false, cost_minor: Some(2000), tax_class: TaxClass::ItbisStandard, track_stock: true, sort: 0, image: None, art: None, description: None }).unwrap();
}
fn sell_tracked(c: &mut rusqlite::Connection, key: &str, id: &str, qty: i64) -> String {
    let mut l = crate::core::cart::CartLine::new(key, id, qty, 5000, TaxClass::ItbisStandard, 1800); l.item_id = Some(id.into()); l.unit_cost_minor = Some(2000);
    let t = crate::core::cart::totals(&crate::core::cart::with_toggles(&[l], true, 1800, false, 1600), None, 0);
    repos::checkout(c, &CheckoutRequest { idempotency_key: key, totals: &t, payments: &[PaymentIn::new("CASH", t.total_minor())], buyer_rnc: None, buyer_name: None, note: None }).unwrap()
}
fn on_hand(c: &rusqlite::Connection, id: &str) -> i64 { crate::app::extras::stock_levels(c).into_iter().find(|r| r.s("id") == id).map(|r| r.l("qty")).unwrap() }
#[test] fn m1_stock_goes_down_on_sale_and_back_on_refund_and_void() {
    let mut c = db::open_memory().unwrap(); tracked(&c, "ron"); crate::app::extras::stock_move(&c, "ron", 10_000, "PURCHASE", Some(2000)).unwrap();
    let a = sell_tracked(&mut c, "a", "ron", 3000); assert_eq!(on_hand(&c, "ron"), 7000);
    sales::refund(&mut c, &a, "CASH", "ra").unwrap(); assert_eq!(on_hand(&c, "ron"), 10_000);
    repos::set_setting(&c, send_hold::KEY, Some("30")).unwrap(); let b = sell_tracked(&mut c, "b", "ron", 2000); assert_eq!(on_hand(&c, "ron"), 8000);
    assert_eq!(sales::void_in_window(&mut c, &b, "vb").unwrap(), VoidResult::Deleted); assert_eq!(on_hand(&c, "ron"), 10_000);
    assert_eq!(crate::app::extras::stock_levels(&c).len(), 1);
}
#[test] fn m2_cogs_recorded_when_cost_known() {
    let mut c = db::open_memory().unwrap(); tracked(&c, "ron"); let a = sell_tracked(&mut c, "a", "ron", 2000);
    assert_eq!(sales::sale(&c, &a).unwrap().unwrap().l("cogs_minor"), 4000);
}
#[test] fn m3_stock_rejects_bad_moves() {
    let c = db::open_memory().unwrap(); tracked(&c, "ron");
    assert!(crate::app::extras::stock_move(&c, "ron", 0, "PURCHASE", None).is_err());
    assert!(crate::app::extras::stock_move(&c, "ron", 5, "SALE", None).is_err());
}
#[test] fn m4_cash_in_out_change_the_expected_drawer_only() {
    let c = db::open_memory().unwrap();
    cash::movement(&c, "PAY_IN", 50_000, Some("cambio")).unwrap(); cash::movement(&c, "PAY_OUT", 20_000, Some("hielo")).unwrap();
    assert_eq!(cash::expected_of(&c, &cash::current(&c).unwrap()).unwrap(), 30_000);
    assert!(cash::movement(&c, "PAY_OUT", -1, None).is_err());
    assert_eq!(scalar(&c, "SELECT COUNT(*) FROM sales", []).unwrap(), 0);
}
#[test] fn m5_open_with_twice_corrects_the_float() {
    let mut c = db::open_memory().unwrap();
    cash::open_with(&mut c, 100_000, &chrono::Local).unwrap(); cash::open_with(&mut c, 150_000, &chrono::Local).unwrap();
    assert_eq!(cash::expected_of(&c, &cash::current(&c).unwrap()).unwrap(), 150_000);
    assert_eq!(one(&c, "SELECT opening_float_minor f FROM cash_sessions WHERE closed_at IS NULL", []).unwrap().unwrap().l("f"), 150_000);
}
#[test] fn m6_demo_data_loads_once_and_has_folders() {
    // Since 0.9.22 the example catalog exists only inside the tests (no "Cargar ejemplos" in the app) — same on desktop.
    let mut c = db::open_memory().unwrap();
    assert_eq!(repos::load_demo(&mut c).unwrap(), 6); assert_eq!(repos::load_demo(&mut c).unwrap(), 0);
    assert_eq!(repos::categories(&c).unwrap().len(), 3); assert_eq!(repos::items(&c).unwrap().len(), 6);
}
#[test] fn m7_deleting_a_folder_moves_products_to_top_level() {
    let mut c = db::open_memory().unwrap(); repos::load_demo(&mut c).unwrap();
    let cat = repos::categories(&c).unwrap()[0].id.clone(); let n = repos::items(&c).unwrap().iter().filter(|i| i.category_id.as_deref() == Some(&cat)).count();
    repos::remove_category(&mut c, &cat).unwrap();
    assert_eq!(repos::categories(&c).unwrap().len(), 2); let items = repos::items(&c).unwrap(); assert_eq!(items.len(), 6);
    assert_eq!(items.iter().filter(|i| i.category_id.is_none()).count(), n);
}
#[test] fn m9_update_decisions() {
    assert!(update::newer("0.5.5", "0.5.4")); assert!(!update::newer("0.5.4", "0.5.4")); assert!(update::newer("0.10.0", "0.9.9"));
    assert!(!update::sha_matches("aa", "bb")); let h = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"; assert!(update::sha_matches(&h.to_uppercase(), h)); assert!(!update::sha_matches("ab", "ab"), "a malformed hash never matches");
    assert!(!update::url_ok("http://evil.example/x")); assert!(update::url_ok("https://cajitard.com/app/x.dmg"));
    let m = r#"{"windows":{"versionName":"0.5.5","url":"https://x/w.exe","sha256":"00","size":1},"mac":{"versionName":"0.5.5","url":"https://x/m.dmg","sha256":"11","size":2}}"#;
    assert_eq!(update::parse(m, "mac").unwrap().unwrap().sha256, "11"); assert_eq!(update::parse(m, "windows").unwrap().unwrap().sha256, "00");
}
#[test] fn m10_sequence_warnings_near_end_and_expiry() {
    let c = db::open_memory().unwrap();
    let exp = (chrono::Local::now().date_naive() + chrono::Duration::days(10)).format("%Y-%m-%d").to_string();
    seq::add(&c, "TESTECF", 32, 1, 10, Some(&exp), None).unwrap();
    for _ in 0..9 { seq::allocate(&c, "TESTECF", 32, None).unwrap(); }
    assert!(!seq::warnings(&c, "TESTECF").is_empty());
}
#[test] fn m11_expired_range_is_not_used() {
    let c = db::open_memory().unwrap(); seq::add(&c, "TESTECF", 32, 1, 10, Some("2020-01-01"), None).unwrap();
    assert!(!seq::has_usable(&c, "TESTECF", 32)); assert_eq!(seq::allocate(&c, "TESTECF", 32, None).unwrap(), None);
}
#[test] fn m12_tax_rate_change_is_effective_dated() {
    let mut c = db::open_memory().unwrap(); let today = repos::today();
    assert_eq!(repos::rate_bp(&c, TaxClass::ItbisStandard, &today), 1800);
    repos::change_rate(&mut c, TaxClass::ItbisStandard, 1600, "2099-01-01").unwrap();
    assert_eq!(repos::rate_bp(&c, TaxClass::ItbisStandard, &today), 1800); assert_eq!(repos::rate_bp(&c, TaxClass::ItbisStandard, "2099-06-01"), 1600);
}

// ---- QaI18nTest
fn maps() -> (std::collections::HashMap<String, String>, std::collections::HashMap<String, String>) {
    let es: std::collections::HashMap<String, String> = serde_json::from_str(include_str!("../../assets/i18n/es.json")).unwrap();
    let en: std::collections::HashMap<String, String> = serde_json::from_str(include_str!("../../assets/i18n/en.json")).unwrap();
    // what the app really shows: Android strings + desktop strings/overrides
    let es = es.keys().chain(en.keys()).map(|k| (k.clone(), i18n::t("es", k))).collect();
    let en = en.keys().map(|k| (k.clone(), i18n::t("en", k))).collect();
    (es, en)
}
#[test] fn i1_same_keys_in_spanish_and_english() {
    let es: std::collections::HashMap<String, String> = serde_json::from_str(include_str!("../../assets/i18n/es.json")).unwrap();
    let en: std::collections::HashMap<String, String> = serde_json::from_str(include_str!("../../assets/i18n/en.json")).unwrap();
    let (a, b): (Vec<_>, Vec<_>) = (es.keys().filter(|k| !en.contains_key(*k)).collect(), en.keys().filter(|k| !es.contains_key(*k)).collect());
    assert!(a.is_empty(), "missing in EN: {a:?}"); assert!(b.is_empty(), "missing in ES: {b:?}");
}
#[test] fn i2_no_empty_texts() {
    let (es, en) = maps();
    let bad: Vec<_> = es.iter().chain(en.iter()).filter(|(k, v)| v.trim().is_empty() && k.as_str() != "rcv_motivo_0").map(|(k, _)| k.clone()).collect();
    assert!(bad.is_empty(), "{bad:?}");
}
#[test] fn i3_placeholders_match() {
    let (es, en) = maps();
    let marks = |s: &str| { let mut v: Vec<String> = vec![]; let b = s.as_bytes();
        for i in 0..b.len() { if b[i] == b'%' && i + 1 < b.len() && (b[i + 1] == b's' || b[i + 1] == b'd') { v.push(s[i..i + 2].into()); } }
        v.extend(std::iter::repeat_n("{x}".to_string(), s.matches("{x}").count())); v.sort(); v };
    let bad: Vec<_> = es.keys().filter(|k| marks(&es[*k]) != marks(en.get(*k).map(|s| s.as_str()).unwrap_or(""))).cloned().collect();
    assert!(bad.is_empty(), "{bad:?}");
}
#[test] fn i4_spanish_uses_tu_not_usted() {
    let (es, _) = maps();
    let words = ["usted", "Usted", "su terminal", "Verifique", "Escriba", "escriba", "Elija", "elija", "Revise", "Siga", "Seleccione", "Ingrese", "Presione", "Toque", "Necesita un", "Guárdelos",
        "Verifíquelos", "recibirá", "Confírmelos", "Permita", "Cuente", "Consulte", "llénelo", "Emparéjela", "impórtelo", "Empareje", "Cierre RLabel", "Si lo deja", "Cuando escribe ", "Active \"", "le dieron", "le autorizó", "sus comprobantes", "su certificado", "su negocio", "su internet", "su proveedor", "su RNC", "Puede vender"];
    let is_word = |v: &str, w: &str| v.match_indices(w).any(|(i, _)| {
        let before = v[..i].chars().last().is_none_or(|c| !c.is_alphanumeric()); let after = v[i + w.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric()); before && after });
    let bad: Vec<_> = es.iter().filter(|(k, v)| k.as_str() != "ecf_contingency_legend" && words.iter().any(|w| is_word(v, w))).map(|(k, v)| format!("{k}: {v}")).collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
#[test] fn i5_required_labels() {
    let t = |k: &str| i18n::t("es", k);
    assert_eq!(t("menu"), "Opciones"); assert_eq!(t("tax_18"), "18%"); assert_eq!(t("tax_16"), "16%"); assert_eq!(t("tax_exempt"), "Exento");
    assert_eq!(t("tax_pick_hint"), "Elige 18%, 16% o Exento en cada producto"); assert_eq!(t("toggle_tip"), "10% Propina legal");
    assert_eq!(t("sub_start"), "Suscribirse"); assert_eq!(t("sub_btn_subscribe"), "Suscribirse");
    assert_eq!(t("sub_alert_title"), "PAGAR SUSCRIPCIÓN"); assert_eq!(t("sub_alert_lose"), "PERDERÁS ACCESO A LA DGII"); assert_eq!(t("sub_pay_now"), "Pagar ahora");
    assert_eq!(t("sub_wz_pay"), "Pagar con HandyPay"); assert!(t("sub_price_month").contains("ITBIS incluido"));
    assert_eq!(i18n::t("en", "zz_none"), "zz_none", "unknown key falls back to itself");
}
#[test] fn i6_sale_dates_use_dominican_time_not_raw_utc() {
    assert_eq!(crate::fmt::local_time("2026-11-20T16:30:00Z"), "20/11/26 12:30");
    assert_eq!(crate::fmt::receipt_time("2026-11-20T16:30:00Z"), "20-11-2026 12:30");
    assert!(!crate::fmt::local_time("2026-11-20T16:30:00Z").contains("T16:30"));
}

// ---- QaR21Test (16 % × Editar × recibo, propina in Cuadre = Reportes, Dividir pago, RNC de la DGII)
#[test] fn r01_line_can_be_18_16_or_exempt() {
    let mut a = vm(); add(&mut a, "Café"); // RD$50 sin ITBIS
    assert!(!a.cart[0].tax_chosen); assert!(!a.can_charge()); assert_eq!(a.totals().total_minor(), 5000);
    tax(&mut a, TaxClass::ItbisReduced); assert_eq!(a.totals().total_minor(), 5800);
    assert_eq!((a.totals().itbis_red_minor, a.totals().itbis_std_minor), (800, 0));
    tax(&mut a, TaxClass::ItbisStandard); assert_eq!(a.totals().total_minor(), 5900);
    tax(&mut a, TaxClass::ItbisExempt); assert_eq!(a.totals().total_minor(), 5000); assert_eq!(a.totals().exempt_minor, 5000);
    a.set_tip(true).unwrap(); tax(&mut a, TaxClass::ItbisReduced); assert_eq!(a.totals().total_minor(), 5000 + 800 + 500, "propina 10% sin ITBIS on top of 16%");
}
#[test] fn r02_mixed_rates_in_one_cart() {
    let mut a = vm(); add(&mut a, "Café"); add(&mut a, "Pan");
    let cafe = a.cart.iter().find(|l| l.description == "Café").unwrap().key.clone();
    let pan = a.cart.iter().find(|l| l.description == "Pan").unwrap().key.clone();
    a.set_line_tax(&cafe, TaxClass::ItbisStandard);
    a.set_line_tax(&pan, TaxClass::ItbisReduced);
    assert_eq!(a.totals().itbis_std_minor, money::pct(a.cart.iter().find(|l| l.description == "Café").unwrap().unit_price_minor, 1800));
    assert_eq!(a.totals().itbis_red_minor, money::pct(a.cart.iter().find(|l| l.description == "Pan").unwrap().unit_price_minor, 1600));
    assert!(a.can_charge());
}
#[test] fn r03_16_sale_is_stored_reduced_and_receipt_says_itbis_16() {
    let mut a = vm(); add(&mut a, "Café"); add(&mut a, "Pan"); tax(&mut a, TaxClass::ItbisReduced); let id = pay(&mut a);
    for l in sales::lines(&a.conn, &id).unwrap() { assert_eq!(l.s("tax_class"), "ITBIS_REDUCED"); assert_eq!(l.l("tax_rate_bp"), 1600); }
    let s = sales::sale(&a.conn, &id).unwrap().unwrap(); assert_eq!(s.l("itbis_minor"), money::pct(s.l("taxable_minor"), 1600));
    let txt = receipt(&a, &id, true, 32); assert!(txt.contains("ITBIS 16%"), "{txt}"); assert!(!txt.contains("ITBIS 18%"));
}
#[test] fn r04_receipt_says_itbis_18_for_a_normal_sale() {
    let mut a = vm(); add(&mut a, "Café"); let id = pay(&mut a); assert!(receipt(&a, &id, true, 32).contains("ITBIS 18%"));
}
#[test] fn r05_edit_keeps_the_original_16() {
    let mut a = vm(); repos::set_setting(&a.conn, send_hold::KEY, Some("30")).unwrap();
    add(&mut a, "Café"); tax(&mut a, TaxClass::ItbisReduced); let before = a.totals().total_minor(); let id = pay(&mut a);
    a.edit_sale(&id).unwrap();
    assert_eq!(a.cart[0].tax_class, TaxClass::ItbisReduced, "editing keeps that sale's 16%"); assert_eq!(a.totals().total_minor(), before);
    let new_id = pay(&mut a);
    for l in sales::lines(&a.conn, &new_id).unwrap() { assert_eq!(l.s("tax_class"), "ITBIS_REDUCED", "the corrected sale is still 16%"); }
}
#[test] fn r06_edit_of_an_18_sale_keeps_18() {
    let mut a = vm(); repos::set_setting(&a.conn, send_hold::KEY, Some("30")).unwrap();
    add(&mut a, "Café"); tax(&mut a, TaxClass::ItbisStandard); let id = pay(&mut a);
    a.edit_sale(&id).unwrap(); assert_eq!(a.cart[0].tax_class, TaxClass::ItbisStandard);
    a.cancel_edit(); assert!(a.cart.is_empty());
}
#[test] fn r07_reports_and_cuadre_split_16_and_18() {
    let mut a = vm(); add(&mut a, "Café"); tax(&mut a, TaxClass::ItbisStandard); pay(&mut a); add(&mut a, "Café"); tax(&mut a, TaxClass::ItbisReduced); pay(&mut a);
    let st = all_time(&a); assert_eq!(st.base.itbis_minor, 1700); assert_eq!(st.total_minor, 5900 + 5800);
    assert_eq!(a.cuadre_view().unwrap().sales_no_tip(), 5900 + 5800);
    assert_eq!(scalar(&a.conn, "SELECT SUM(itbis_minor) FROM sale_lines WHERE tax_class='ITBIS_REDUCED'", []).unwrap(), 800);
}
#[test] fn r08_cuadre_sales_without_tip_equal_reports_total_and_cash_stays_right() {
    let mut a = vm(); a.set_tip(true).unwrap(); add(&mut a, "Café"); let id = pay(&mut a);
    let c = a.cuadre_view().unwrap(); let st = all_time(&a);
    assert_eq!((c.sales_total, c.sales_tip, c.sales_no_tip()), (6400, 500, 5900));
    assert_eq!(st.total_minor, c.sales_no_tip(), "Cuadre Ventas == Reportes Total vendido"); assert_eq!(st.tip_minor, c.tip);
    assert_eq!(c.drawer.expected() - c.drawer.opening, 6400, "cash count includes the propina paid in cash"); assert_eq!(c.net_total(), 5900);
    let tr = |k: &str| i18n::t("es", k);
    let sum: std::collections::HashMap<String, String> = crate::fmt::summary(&c, &tr, "es").into_iter().collect();
    assert_eq!(sum[&tr("cq_step2")], money::format_rd(5900)); assert_eq!(sum[&tr("cq_total_with_tip")], money::format_rd(6400));
    sales::refund(&mut a.conn, &id, "CASH", "rf").unwrap();
    let c2 = a.cuadre_view().unwrap(); let st2 = all_time(&a);
    assert_eq!((c2.net_total(), st2.total_minor, c2.tip), (0, 0, 0)); assert_eq!(c2.drawer.opening, c2.drawer.expected());
}
#[test] fn r09_split_part_works_from_any_method() {
    use crate::app::split_part;
    assert_eq!(split_part("CARD", Some(3000), None, 6400), Some(3000)); assert_eq!(split_part("TRANSFER", Some(3000), None, 6400), Some(3000));
    assert_eq!(split_part("STORE_CREDIT", Some(3000), None, 6400), Some(3000)); assert_eq!(split_part("CASH", Some(2000), Some(50000), 6400), Some(2000));
    assert_eq!(split_part("CASH", None, Some(4000), 6400), Some(4000), "cash first without a typed amount uses the cash given");
    assert_eq!(split_part("CARD", Some(6400), None, 6400), None, "a part must leave something for the other method");
    assert_eq!(split_part("CARD", None, None, 6400), None); assert_eq!(split_part("CARD", Some(0), None, 6400), None);
}
#[test] fn r10_card_first_then_cash_is_stored_and_cash_drawer_only_gets_cash() {
    // Through the real checkout: Tarjeta → "Monto de esta parte" 20 → Pagar una parte → Efectivo RD$50 → Cobrar.
    let mut a = vm(); add(&mut a, "Café"); tax(&mut a, TaxClass::ItbisStandard); let tot = a.totals().total_minor(); assert_eq!(tot, 5900);
    a.start_checkout(); a.co.method = "CARD".into(); a.co.pay_ref = "1234".into(); a.co.split_amt = "20".into(); a.split();
    assert_eq!(a.remaining(), 3900);
    a.co.method = "CASH".into(); a.co.typing = "50".into(); assert!(a.can_finish());
    let id = a.finish().unwrap();
    let m: std::collections::BTreeMap<String, i64> = sales::payments(&a.conn, &id).unwrap().iter().map(|p| (p.s("method"), p.l("amount_minor"))).collect();
    assert_eq!(m, [("CARD".to_string(), 2000), ("CASH".to_string(), 3900)].into_iter().collect());
    assert_eq!(sales::payments(&a.conn, &id).unwrap().iter().map(|p| p.l("change_minor")).sum::<i64>(), 1100);
    assert_eq!(a.cuadre_view().unwrap().drawer.cash_sales, 3900);
}
#[test] fn r11_dgii_rnc_is_the_subscription_rnc() {
    let a = vm(); assert_eq!(sub::dgii_rnc(&a.conn), None);
    repos::save_business(&a.conn, &Business { legal_name: "Colmado SRL".into(), trade_name: Some("Colmado".into()), rnc: "131000002".into(), address: Some("Calle 1".into()), phone: None, env: "TESTECF".into() }).unwrap();
    assert_eq!(sub::dgii_rnc(&a.conn).as_deref(), Some("131000002")); assert_eq!(sub::identity(&a.conn).0.as_deref(), Some("131000002"));
}

// ---- QaR22 (no demo)
#[test] fn d01_old_demo_setting_goes_back_to_the_real_setup() {
    use crate::ecf::processor::demo_off;
    let c = db::open_memory().unwrap(); let s = |v: &str| repos::set_setting(&c, "dgii.mode", Some(v)).unwrap(); let g = || repos::setting(&c, "dgii.mode");
    s("DEMO"); assert_eq!(demo_off(&c, false).as_deref(), Some("NONE")); assert_eq!(g().as_deref(), Some("NONE"));
    s("DEMO"); assert_eq!(demo_off(&c, true).as_deref(), Some("DIRECT")); assert_eq!(g().as_deref(), Some("DIRECT"));
    s("DEMO"); repos::set_setting(&c, "dgii.provider.url", Some("https://prov.example")).unwrap(); assert_eq!(demo_off(&c, true).as_deref(), Some("PROVIDER"));
    s("DIRECT"); assert_eq!(demo_off(&c, true), None, "a real setup is left alone"); assert_eq!(g().as_deref(), Some("DIRECT"));
}
#[test] fn d02_the_app_ignores_demo_mode_even_if_it_is_still_saved() {
    let mut c = db::open_memory().unwrap();
    repos::save_business(&c, &Business { legal_name: "Colmado SRL".into(), trade_name: None, rnc: "101000001".into(), address: Some("Calle 1".into()), phone: None, env: "TESTECF".into() }).unwrap();
    repos::set_setting(&c, "dgii.mode", Some("DEMO")).unwrap(); seq::add(&c, "TESTECF", 32, 1, 100, None, None).unwrap();
    let t = crate::core::cart::totals(&[crate::core::cart::CartLine::new("a", "x", 1000, 10000, TaxClass::ItbisStandard, 1800)], None, 0);
    repos::checkout(&mut c, &CheckoutRequest { idempotency_key: "k1", totals: &t, payments: &[PaymentIn::new("CASH", t.total_minor())], buyer_rnc: None, buyer_name: None, note: None }).unwrap();
    let app = EcfProcessor::new(crate::ecf::tests::tablet_certs());   // how the app builds it (no simulator)
    assert!(app.transport(&c).is_none(), "no simulated transport"); assert!(!app.setup_status(&c).complete(), "setup is not 'complete' in demo");
    assert_eq!(app.prepare_all(&mut c).unwrap(), 0, "nothing is prepared or 'sent' by a simulator");
    assert_eq!(one(&c, "SELECT state FROM e_cf_queue", []).unwrap().unwrap().s("state"), "PENDING_SETUP", "the sale waits for a real setup");
}
#[test] fn d03_app_start_turns_demo_off_and_keeps_the_data() {
    let d = dir(); { let a = vm_at(&d, true); repos::set_setting(&a.conn, "dgii.mode", Some("DEMO")).unwrap(); }
    let a = vm_at(&d, false);
    assert_ne!(repos::setting(&a.conn, "dgii.mode").as_deref(), Some("DEMO")); assert_eq!(a.items.len(), 6, "products are kept");
    assert!(EcfProcessor::new(a.certs.clone()).transport(&a.conn).is_none() || repos::setting(&a.conn, "dgii.mode").as_deref() == Some("DIRECT"));
}
#[test] fn d04_receipt_says_simulado_only_for_documents_that_really_went_through_the_simulator() {
    let mut a = vm();
    repos::save_business(&a.conn, &Business { legal_name: "Colmado SRL".into(), trade_name: None, rnc: "101000001".into(), address: Some("Calle 1".into()), phone: None, env: "TESTECF".into() }).unwrap();
    add(&mut a, "Pan"); let x = pay(&mut a); add(&mut a, "Pan"); let y = pay(&mut a);
    seq::add(&a.conn, "TESTECF", 32, 1, 100, None, None).unwrap();
    let range = one(&a.conn, "SELECT id FROM encf_sequence_ranges", []).unwrap().unwrap().s("id");
    for (i, (sid, encf, track)) in [(&x, "E320000000001", "SIM-E320000000001"), (&y, "E320000000002", "abc-123")].into_iter().enumerate() {
        a.conn.execute("INSERT INTO encf_allocations(encf,range_id,seq_value,sale_id,state,allocated_at) VALUES(?,?,?,?,'ASSIGNED',?)", rusqlite::params![encf, range, i as i64 + 1, sid, ids::iso()]).unwrap();
        a.conn.execute("UPDATE e_cf_queue SET encf=?, state='ACCEPTED', track_id=? WHERE sale_id=?", rusqlite::params![encf, track, sid]).unwrap();
    }
    repos::set_setting(&a.conn, "dgii.mode", Some("DEMO")).unwrap();
    assert!(receipt(&a, &x, true, 32).contains("SIMULADO")); assert!(!receipt(&a, &y, true, 32).contains("SIMULADO"));
}
#[test] fn d05_no_demo_texts_left_in_the_app() {
    for lang in ["es", "en"] { for k in ["load_demo", "demo_mode", "demo_mode_help", "demo_on", "demo_off", "ts_simulated"] { assert_eq!(i18n::t(lang, k), k, "{lang}/{k} removed"); } }
    assert!(!i18n::t("es", "faq_a9").to_lowercase().contains("demostración"));
}
