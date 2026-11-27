//! QA A/B/C — the on-screen checks (Android QaComposeTest / QaR21ComposeTest / QaR22ComposeTest + the cart dialogs), run on the REAL
//! Slint UI of this build, headless (software renderer). Each check drives the same callbacks a click would and reads back what the
//! screen is bound to; a PNG of the screen is saved per check. CI runs it on macos-latest (B) and windows-latest (C).
//! Usage: qa_ui [out_dir]. Exit code 1 if any check fails. Never touches the network (the relay URL points at a closed local port)
//! nor the keychain (memory certificate store).
use cajitard::app::{self, App};
use cajitard::core::{ids, money};
use cajitard::data::{db, repos};
use cajitard::i18n;
use cajitard::ui::*;
use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, Model, PhysicalSize};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

thread_local! { static CLOCK: Cell<Duration> = const { Cell::new(Duration::ZERO) }; }
struct Headless { window: Rc<MinimalSoftwareWindow> }
impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> { Ok(self.window.clone()) }
    fn duration_since_start(&self) -> Duration { CLOCK.with(|c| c.get()) }
}
const W: u32 = 1280; const H: u32 = 800;
const NOW: i64 = 1_800_000_000_000; const D: i64 = 86_400_000;

fn shot(window: &MinimalSoftwareWindow, out: &Path, name: &str) {
    for _ in 0..4 { CLOCK.with(|c| c.set(c.get() + Duration::from_secs(1))); slint::platform::update_timers_and_animations(); }
    window.request_redraw();
    let mut buf = vec![PremultipliedRgbaColor::default(); (W * H) as usize];
    window.draw_if_needed(|r| { r.render(&mut buf, W as usize); });
    let bytes: Vec<u8> = buf.iter().flat_map(|p| [p.red, p.green, p.blue]).collect();
    let f = std::fs::File::create(out.join(format!("{name}.png"))).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), W, H);
    enc.set_color(png::ColorType::Rgb); enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&bytes).unwrap();
}
fn ui_src(f: &str) -> String { std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui").join(f)).unwrap() }
macro_rules! ensure { ($c:expr, $($m:tt)*) => { if !$c { return Err(format!($($m)*)); } } }

struct Env { ui: AppWindow, st: Rc<RefCell<App>>, window: Rc<MinimalSoftwareWindow>, out: PathBuf, n: usize }
impl Env {
    /// Fresh database for each check (like a fresh AppVm): `demo` = the 6-product test catalog.
    fn reset(&mut self, demo: bool) {
        ids::set_now_ms(0);
        self.n += 1;
        let tmp = std::env::temp_dir().join(format!("cajitard-qaui-{}-{}", std::process::id(), self.n));
        let _ = std::fs::remove_dir_all(&tmp);
        let mut a = App::with_conn(db::open_memory().unwrap(), &tmp).unwrap();
        repos::set_setting(&a.conn, "sub.base", Some("http://127.0.0.1:9")).unwrap();   // offline relay, like subClientFactory = { throw IOException }
        if demo { repos::load_demo(&mut a.conn).unwrap(); a.reload().unwrap(); }
        *self.st.borrow_mut() = a;
        self.sync();
    }
    fn sync(&self) { self.st.borrow_mut().sync(&self.ui); }
    fn add(&self, name: &str) { let id = self.st.borrow().items.iter().find(|i| i.name == name).unwrap().id.clone(); self.ui.global::<Pos>().invoke_tap_tile(1, id.into()); }
    fn screen(&self) -> String { self.st.borrow().screen.clone() }
    fn shot(&self, name: &str) { self.sync(); shot(&self.window, &self.out, name); }
}
fn t(k: &str) -> String { i18n::t("es", k) }

// ---- the checks (same ids as docs/QA-funcionalidades.md)
fn v19(e: &mut Env) -> Result<(), String> {
    e.reset(true); e.add("Café"); e.sync(); let pos = e.ui.global::<Pos>();
    ensure!(pos.get_total_text() == "RD$50.00", "no rate yet: {}", pos.get_total_text());
    ensure!(!pos.get_can_pay(), "Cobrar must stay blocked until a rate is chosen");
    ensure!(pos.get_tax_hint() == t("tax_pick_hint"), "hint {}", pos.get_tax_hint());
    let key = e.st.borrow().cart[0].key.clone();
    pos.invoke_set_line_tax(key.into(), 1); e.sync();
    ensure!(pos.get_total_text() == "RD$59.00", "18%: {}", pos.get_total_text());
    ensure!(pos.get_can_pay(), "Cobrar after 18%");
    pos.invoke_toggle_tip(); e.sync(); ensure!(pos.get_total_text() == "RD$64.00", "propina on: {}", pos.get_total_text());
    ensure!(t("menu") == "Opciones", "Opciones button");
    e.shot("v19-tasa-por-linea"); Ok(())
}
fn c01(e: &mut Env) -> Result<(), String> {
    e.reset(true); e.add("Café"); e.add("Empanada"); e.add("Pan"); e.sync();
    let pos = e.ui.global::<Pos>(); let src = ui_src("pos.slint");
    for k in ["tax_18", "tax_16", "tax_exempt", "toggle_tip"] {
        ensure!(src.contains(&format!("T.t(\"{k}\")")), "label {k} not on screen");
    }
    ensure!(t("tax_18") == "18%" && t("tax_16") == "16%" && t("tax_exempt") == "Exento" && t("toggle_tip") == "10% Propina legal", "labels");
    ensure!(t("tax_pick_hint") == "Elige 18%, 16% o Exento en cada producto", "hint");
    ensure!(!pos.get_can_pay() && pos.get_tax_hint() == t("tax_pick_hint"), "blocked until every line has a rate");
    e.shot("c01-sin-tasa");
    let keys: Vec<String> = e.st.borrow().cart.iter().map(|l| l.key.clone()).collect();
    pos.invoke_set_line_tax(keys[0].clone().into(), 1);
    pos.invoke_set_line_tax(keys[1].clone().into(), 2);
    pos.invoke_set_line_tax(keys[2].clone().into(), 4);
    e.sync();
    ensure!(pos.get_can_pay(), "Cobrar after 18/16/Exento");
    ensure!(pos.get_tax_hint() == "", "hint gone {}", pos.get_tax_hint());
    e.shot("c01-mixto-18-16-exento"); Ok(())
}
fn v12(e: &mut Env) -> Result<(), String> {
    e.reset(true);
    { let mut a = e.st.borrow_mut(); ids::set_now_ms(NOW);
      let j = serde_json::json!({"rnc": "131234567", "name": "Colmado", "state": "expired", "period_end": NOW - D, "grace_ends": NOW + 3 * D - 1000, "enforce": true,
        "payments_available": true, "can_manage": false, "grace_days": 5, "offline_days": 7, "prices": {"monthly": {"amount_cents": 100000}, "currency": "dop"}}).to_string();
      cajitard::sub::save_ok(&a.conn, &j, NOW); a.sub_load(); }
    e.add("Café"); e.sync(); let sb = e.ui.global::<Sb>(); let src = ui_src("sub.slint");
    ensure!(sb.get_banner(), "red banner not shown");
    ensure!(sb.get_banner_days() == "3 DÍAS", "days {}", sb.get_banner_days());
    for k in ["sub_alert_title", "sub_alert_lose", "sub_pay_now"] { ensure!(src.contains(&format!("T.t(\"{k}\")")), "{k} not in banner"); }
    ensure!(t("sub_alert_title") == "PAGAR SUSCRIPCIÓN" && t("sub_alert_lose") == "PERDERÁS ACCESO A LA DGII" && t("sub_pay_now") == "Pagar ahora", "banner copy");
    e.shot("v12-banner-rojo");
    sb.invoke_pay_now(); ensure!(e.screen() == "sub", "Pagar ahora → {}", e.screen());
    ids::set_now_ms(0); Ok(())
}
fn v13(e: &mut Env) -> Result<(), String> {
    e.reset(true); e.st.borrow_mut().go("sub"); e.sync(); let sb = e.ui.global::<Sb>();
    ensure!(sb.get_need_rnc(), "without RNC 'Mis facturas' must be hidden (row is `if !Sb.need-rnc`)");
    ensure!(ui_src("sub.slint").contains("if !Sb.need-rnc: Rectangle { height: 76px"), "Mis facturas row guard changed");
    sb.invoke_start(); e.sync(); ensure!(e.screen() == "sub_wizard", "Suscribirse → {}", e.screen());
    ensure!(sb.get_price_month().contains("RD$1,000.00") && sb.get_price_month().contains("ITBIS incluido"), "price {}", sb.get_price_month());
    e.shot("v13-asistente-paso1");
    sb.invoke_wz_next(); e.sync(); ensure!(sb.get_wz_step() == 2, "step {}", sb.get_wz_step());
    let next_ok = |r: &str| r.chars().count() == 9 || r.chars().count() == 11;   // the Siguiente button's `enabled:` in sub.slint
    ensure!(ui_src("sub.slint").contains("enabled: Sb.wz-rnc.character-count == 9 || Sb.wz-rnc.character-count == 11"), "Siguiente rule changed");
    ensure!(!next_ok(&sb.get_wz_rnc()), "Siguiente enabled without RNC");
    sb.set_wz_rnc("131234567".into()); ensure!(next_ok(&sb.get_wz_rnc()), "RNC must enable Siguiente");
    e.shot("v13-asistente-paso2"); Ok(())
}
fn v14(e: &mut Env) -> Result<(), String> {
    e.reset(true); { let a = e.st.borrow(); cajitard::sub::save_manual(&a.conn, "131234567", "Colmado"); }
    e.st.borrow_mut().go("sub"); e.sync();
    ensure!(!e.ui.global::<Sb>().get_need_rnc(), "with RNC 'Mis facturas' must show");
    e.shot("v14-mis-facturas"); Ok(())
}
fn c02(e: &mut Env) -> Result<(), String> {
    e.reset(true);
    { let mut a = e.st.borrow_mut(); ids::set_now_ms(NOW);
      let j = serde_json::json!({"rnc": "131234567", "name": "Colmado La Esquina SRL", "state": "none", "period_end": null, "grace_ends": NOW + 3 * D, "cancel_at_period_end": false,
        "can_manage": false, "enforce": true, "payments_available": true, "grace_days": 5, "offline_days": 7,
        "prices": {"currency": "dop", "monthly": {"amount_cents": 100000}, "annual": {"amount_cents": 1000000}}}).to_string();
      cajitard::sub::save_ok(&a.conn, &j, NOW - 3_600_000); cajitard::sub::save_manual(&a.conn, "131234567", "Colmado La Esquina SRL"); a.sub_load(); a.go("sub"); }
    e.sync(); let sb = e.ui.global::<Sb>();
    ensure!(sb.get_price_month().contains("RD$1,000.00 al mes"), "price {}", sb.get_price_month());
    let src = ui_src("sub.slint");
    let shown: Vec<String> = src.match_indices("T.t(\"").map(|(i, _)| { let r = &src[i + 5..]; r[..r.find('"').unwrap()].to_string() }).collect();
    for k in &shown { let v = t(k); ensure!(!v.contains("Anual") && !v.contains("al año"), "annual text on screen: {k} = {v}"); }
    ensure!(!src.contains("annual"), "an annual control is still in sub.slint");
    e.shot("c02-solo-mensual"); ids::set_now_ms(0); Ok(())
}
fn c03(e: &mut Env) -> Result<(), String> {
    e.reset(true);
    { let a = e.st.borrow(); repos::save_business(&a.conn, &repos::Business { legal_name: "Colmado Ejemplo SRL".into(), trade_name: Some("Colmado Ejemplo".into()),
        rnc: "131000002".into(), address: Some("Calle 1".into()), phone: None, env: "TESTECF".into() }).unwrap(); }
    e.st.borrow_mut().go("sub"); e.sync(); let sb = e.ui.global::<Sb>();
    sb.invoke_start(); sb.invoke_wz_next(); e.sync();
    ensure!(sb.get_wz_step() == 2, "step {}", sb.get_wz_step());
    ensure!(sb.get_wz_rnc_locked() == "131000002", "locked RNC {:?}", sb.get_wz_rnc_locked());
    ensure!(ui_src("sub.slint").contains("if Sb.wz-rnc-locked == \"\": Field"), "the editable RNC field must be hidden when locked");
    ensure!(t("sub_rnc_from_dgii") == "Es el RNC de tu configuración DGII", "note");
    let r = sb.get_wz_rnc(); ensure!(r.chars().count() == 9 || r.chars().count() == 11, "Siguiente must be enabled ({r})");
    e.shot("c03-rnc-dgii"); Ok(())
}
fn c04(e: &mut Env) -> Result<(), String> {
    e.reset(true); e.add("Café"); e.ui.global::<Pos>().invoke_pay(); ensure!(e.screen() == "checkout", "Cobrar → {}", e.screen());
    let co = e.ui.global::<Co>();
    co.invoke_method_picked("CARD".into()); co.set_more(true); co.set_split_amt("20".into()); co.invoke_split(); e.sync();
    ensure!(co.get_payments().row_count() == 1, "one part paid, got {}", co.get_payments().row_count());
    ensure!(co.get_remaining_text() == "RD$39.00", "left {}", co.get_remaining_text());
    ensure!(t("payments") == "Pagos" && t("split_pay") == "Pagar una parte con este método" && t("split_amount") == "Monto de esta parte", "labels");
    e.shot("c04-dividir-tarjeta"); Ok(())
}
/// Android PayRefField: "Número del voucher" + «¿Qué es esto?», field "Referencia (opcional)" with its hint, only letters/digits/'-' (40 max),
/// the explainer dialog, and the reference is stored with the payment part.
fn x03(e: &mut Env) -> Result<(), String> {
    e.reset(true); e.add("Café"); e.ui.global::<Pos>().invoke_pay();
    let co = e.ui.global::<Co>(); co.invoke_method_picked("CARD".into()); e.sync();
    co.set_pay_ref("AB 12#-3".into()); co.invoke_ref_edited("AB 12#-3".into());
    ensure!(co.get_pay_ref() == "AB12-3", "filtered ref {}", co.get_pay_ref());
    co.invoke_ref_edited("1".repeat(50).into()); ensure!(co.get_pay_ref().len() == 40, "40 max, got {}", co.get_pay_ref().len());
    co.set_pay_ref("AB12-3".into()); co.invoke_ref_edited("AB12-3".into());
    let src = ui_src("checkout.slint");
    for k in ["ref_card_label", "ref_optional", "ref_card_hint", "what_is_this", "ref_card_title", "ref_card_body"] { ensure!(src.contains(k), "checkout.slint lacks {k}"); }
    ensure!(!src.contains("\"monospace\""), "generic monospace drops accents (APROBACIÓN) on macOS");
    ensure!(t("ref_card_label") == "Número del voucher" && t("ref_optional") == "Referencia (opcional)" && t("what_is_this") == "¿Qué es esto?", "labels");
    co.set_ref_help(true); e.shot("x03-voucher-ayuda"); co.set_ref_help(false);
    co.set_split_amt("20".into()); co.invoke_split(); e.sync();
    let r = e.st.borrow().co.payments.first().and_then(|p| p.reference.clone());
    ensure!(r.as_deref() == Some("AB12-3"), "reference stored {:?}", r);
    ensure!(co.get_pay_ref() == "", "field cleared after the part");
    Ok(())
}
fn e01(e: &mut Env) -> Result<(), String> {
    e.reset(false); let pos = e.ui.global::<Pos>();
    ensure!(pos.get_catalog_empty(), "empty catalog expected");
    ensure!(ui_src("pos.slint").contains("T.t(\"add_first\")") && t("add_first") == "Agrega tu primer producto", "first-product text");
    for f in ["pos.slint", "app.slint", "admin.slint", "screens.slint"] { ensure!(!ui_src(f).contains("load_demo"), "{f} still offers Cargar ejemplos"); }
    e.shot("e01-inicio-vacio"); Ok(())
}
fn e02(e: &mut Env) -> Result<(), String> {
    e.reset(false); e.ui.global::<Mn>().invoke_open("dgii_wizard".into()); e.sync();
    let wz = e.ui.global::<Wz>(); ensure!(wz.get_step() == 0, "step {}", wz.get_step());
    let src = ui_src("dgii.slint");
    ensure!(!src.to_lowercase().contains("demo"), "dgii.slint still mentions demo");
    let shown: Vec<String> = src.match_indices("T.t(\"").map(|(i, _)| { let r = &src[i + 5..]; r[..r.find('"').unwrap()].to_string() }).collect();
    for k in &shown { let v = t(k); ensure!(!v.to_lowercase().contains("demostración") && !v.contains("Demo"), "{k}: {v}"); }
    e.shot("e02-dgii-paso1"); Ok(())
}
fn x01(e: &mut Env) -> Result<(), String> {
    // Cart row → LineDialog (Android PosScreen.LineDialog): Cantidad / Descuento %, keypad, OK.
    e.reset(true); e.add("Café"); let key = e.st.borrow().cart[0].key.clone();
    e.ui.global::<Pos>().invoke_edit_line(key.into()); let ld = e.ui.global::<Ld>();
    ensure!(ld.get_open() && ld.get_qty_text() == "Cantidad: 1", "qty {}", ld.get_qty_text());
    ld.invoke_key("<".into()); ld.invoke_key("2".into()); ensure!(ld.get_qty_text() == "Cantidad: 2", "qty {}", ld.get_qty_text());
    ld.invoke_pick(1); ld.invoke_key("1".into()); ld.invoke_key("0".into());
    ensure!(ld.get_disc_text() == "Descuento: 10%", "disc {}", ld.get_disc_text());
    e.shot("x01-linea");
    ld.invoke_ok(); ensure!(!ld.get_open(), "dialog must close");
    let pos = e.ui.global::<Pos>(); let row = pos.get_cart().row_data(0).unwrap();
    ensure!(row.qty == "2" && row.disc == "-RD$10.00", "row qty {} disc {}", row.qty, row.disc);
    ensure!(pos.get_total_text() == money::format_rd(9000 + money::pct(9000, 1800)), "total {}", pos.get_total_text());
    let key = e.st.borrow().cart[0].key.clone(); pos.invoke_edit_line(key.into()); ld.invoke_remove(); ensure!(e.st.borrow().cart.is_empty(), "Quitar must remove the line");
    Ok(())
}
fn x02(e: &mut Env) -> Result<(), String> {
    // A product sold by weight asks "¿Cuánto? (lb)" first (Android ItemDialog), then goes to the cart with that quantity.
    e.reset(true); e.add("Arroz (lb)"); let iq = e.ui.global::<Iq>();
    ensure!(iq.get_open() && e.st.borrow().cart.is_empty(), "weight dialog must open, cart untouched");
    ensure!(iq.get_section() == "¿Cuánto? (lb)" && iq.get_qty_text() == "0 lb" && !iq.get_can_add(), "{} / {}", iq.get_section(), iq.get_qty_text());
    for k in ["1", ".", "5"] { iq.invoke_key(k.into()); }
    ensure!(iq.get_qty_text() == "1.5 lb" && iq.get_price_text() == "RD$67.50" && iq.get_can_add(), "{} {}", iq.get_qty_text(), iq.get_price_text());
    e.shot("x02-peso");
    iq.invoke_add(); ensure!(!iq.get_open(), "dialog must close");
    let row = e.ui.global::<Pos>().get_cart().row_data(0).unwrap(); ensure!(row.qty == "1.5 lb", "row qty {}", row.qty);
    Ok(())
}

fn main() {
    std::env::set_var("CAJITARD_MEMORY_CERTS", "1");
    let out = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "qa-ui".into()));
    std::fs::create_dir_all(&out).unwrap();
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    window.set_size(PhysicalSize::new(W, H));
    slint::platform::set_platform(Box::new(Headless { window: window.clone() })).unwrap();
    let tmp = std::env::temp_dir().join(format!("cajitard-qaui-{}", std::process::id()));
    let st = Rc::new(RefCell::new(App::with_conn(db::open_memory().unwrap(), &tmp).unwrap()));
    let ui = AppWindow::new().unwrap();
    app::wire(&ui, st.clone(), app::Plat::headless());
    ui.show().unwrap();
    let mut e = Env { ui, st, window, out: out.clone(), n: 0 };
    let checks: &[(&str, fn(&mut Env) -> Result<(), String>)] = &[("v12", v12), ("v13", v13), ("v14", v14), ("v19", v19), ("c01", c01), ("c02", c02), ("c03", c03),
        ("c04", c04), ("e01", e01), ("e02", e02), ("x01", x01), ("x02", x02), ("x03", x03)];
    let mut fails = 0; let mut report = String::new();
    for (id, f) in checks {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut e))).unwrap_or_else(|_| Err("panicked".into()));
        let line = match &r { Ok(()) => format!("PASS {id}"), Err(m) => { fails += 1; format!("FAIL {id}: {m}") } };
        println!("{line}"); report += &line; report.push('\n');
    }
    let os = if cfg!(target_os = "macos") { "macos" } else if cfg!(windows) { "windows" } else { "linux" };
    report += &format!("{} checks, {} failed — {os}\n", checks.len(), fails);
    std::fs::write(out.join("qa_ui.txt"), &report).unwrap();
    println!("{} checks, {fails} failed — {os}", checks.len());
    std::process::exit(if fails == 0 { 0 } else { 1 });
}
