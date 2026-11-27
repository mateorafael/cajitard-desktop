//! Headless screenshots of the real UI (software renderer) → screens/*.png. Used on the build box and in CI.
//! Usage: screens [out_dir] [catalog.zip]
use cajitard::app::{self, App};
use cajitard::data::db;
use cajitard::ui::*;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, PremultipliedRgbaColor};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, PhysicalSize};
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

thread_local! { static SIZE: (u32, u32) = (std::env::var("SCREENS_W").ok().and_then(|v| v.parse().ok()).unwrap_or(1280), std::env::var("SCREENS_H").ok().and_then(|v| v.parse().ok()).unwrap_or(800)); }
fn wh() -> (u32, u32) { SIZE.with(|s| *s) }

fn shot(window: &MinimalSoftwareWindow, out: &Path, name: &str) {
    #[allow(non_snake_case)] let (W, H) = wh();
    // let every animation finish
    for _ in 0..4 { CLOCK.with(|c| c.set(c.get() + Duration::from_secs(1))); slint::platform::update_timers_and_animations(); }
    window.request_redraw();
    let mut buf = vec![PremultipliedRgbaColor::default(); (W * H) as usize];
    window.draw_if_needed(|r| { r.render(&mut buf, W as usize); });
    let bytes: Vec<u8> = buf.iter().flat_map(|p| [p.red, p.green, p.blue]).collect();
    let f = std::fs::File::create(out.join(name)).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), W, H);
    enc.set_color(png::ColorType::Rgb); enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&bytes).unwrap();
    println!("{}", out.join(name).display());
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let out = PathBuf::from(args.get(1).cloned().unwrap_or_else(|| "screens".into()));
    let zip = args.get(2).cloned();
    std::fs::create_dir_all(&out)?;
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    window.set_size(PhysicalSize::new(wh().0, wh().1));
    slint::platform::set_platform(Box::new(Headless { window: window.clone() })).unwrap();

    let tmp = std::env::temp_dir().join(format!("cajitard-screens-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let state = Rc::new(RefCell::new(App::with_conn(db::open_memory()?, &tmp)?));
    let ui = AppWindow::new()?;
    app::wire(&ui, state.clone(), app::Plat::headless());
    let sync = |s: &Rc<RefCell<App>>| s.borrow_mut().sync(&ui);
    ui.show()?;

    // 0) first run: empty catalog
    sync(&state); shot(&window, &out, "00-primer-uso.png");

    // 0b) Suscripción before any RNC exists: RNC + name card, and "Tengo un código" right there (open)
    { { let mut a = state.borrow_mut(); a.go("sub"); } ui.global::<Sb>().set_code_open(true); sync(&state); shot(&window, &out, "desktop-sub-0-sin-rnc-codigo.png");
      ui.global::<Sb>().set_code_open(false); let mut a = state.borrow_mut(); a.ops.sub.busy = false; a.screen = "pos".into(); a.ops.stack.clear(); }

    // 1) Mala Noche No! catalog with propina legal on
    if let Some(z) = &zip { state.borrow_mut().import_zip(Path::new(z))?; }
    state.borrow_mut().set_tip(true)?;
    sync(&state); shot(&window, &out, "01-vender-carpetas.png");

    // 2) inside Frozen with a cart (prices before ITBIS → Subtotal + ITBIS 18% + propina)
    let pos = ui.global::<Pos>();
    let frozen = state.borrow().cats.iter().find(|c| c.name == "Frozen").map(|c| c.id.clone());
    if let Some(f) = frozen {
        pos.invoke_select_tab(f.clone().into());
        let ids: Vec<String> = state.borrow().items_in(&f).iter().map(|i| i.id.clone()).collect();
        for (n, id) in ids.iter().take(3).enumerate() { for _ in 0..(if n == 0 { 2 } else { 1 }) { pos.invoke_tap_tile(1, id.clone().into()); } }
    } else {
        let ids: Vec<String> = state.borrow().items.iter().map(|i| i.id.clone()).collect();
        for id in ids.iter().take(3) { pos.invoke_tap_tile(1, id.clone().into()); }
    }
    shot(&window, &out, "02-carpeta-y-carrito.png");

    // 3) "Quitar propina (para llevar)"
    pos.invoke_toggle_tip(); shot(&window, &out, "03-para-llevar.png");
    pos.invoke_toggle_tip();

    // 4) Otro monto dialog
    let oa = ui.global::<Oa>();
    pos.invoke_tap_tile(3, "".into()); for k in ["1", "5", "0"] { oa.invoke_key(k.into()); }
    shot(&window, &out, "04-otro-monto.png");
    oa.set_open(false);

    // 5) Cobrar: cash, RD$ 2,000 given
    pos.invoke_pay(); ui.global::<Co>().invoke_quick(3);
    shot(&window, &out, "05-cobrar.png");

    // 6) finish → receipt preview
    ui.global::<Co>().invoke_finish();
    shot(&window, &out, "06-recibo.png");

    // 7) menu + about
    ui.global::<Rcpt>().invoke_new_sale(); pos.invoke_menu(); shot(&window, &out, "07-menu.png");
    ui.global::<Mn>().invoke_open("about".into()); shot(&window, &out, "08-acerca-de.png");

    ui.global::<Ab>().invoke_back(); ui.global::<Mn>().invoke_back();
    let first_sale = state.borrow().last_sale.clone().unwrap_or_default();

    // a second sale (card) and a third (cash) so reports and the cuadre have something to show
    pos.invoke_back_to_all();
    let ids: Vec<String> = state.borrow().items.iter().map(|i| i.id.clone()).collect();
    for id in ids.iter().skip(3).take(2) { pos.invoke_tap_tile(1, id.clone().into()); }
    pos.invoke_pay(); ui.global::<Co>().invoke_quick(0); ui.global::<Co>().invoke_finish(); ui.global::<Rcpt>().invoke_new_sale();
    for id in ids.iter().skip(5).take(1) { pos.invoke_tap_tile(1, id.clone().into()); }
    pos.invoke_pay(); ui.global::<Co>().invoke_quick(0); ui.global::<Co>().invoke_finish(); ui.global::<Rcpt>().invoke_new_sale();
    let third = state.borrow().last_sale.clone().unwrap_or_default();
    let mn = ui.global::<Mn>();

    // 10) Facturas + detail (30-min hold badge, Editar / Anular)
    pos.invoke_menu(); mn.invoke_open("invoices".into()); shot(&window, &out, "10-facturas.png");
    ui.global::<Fx>().invoke_open(first_sale.clone().into()); shot(&window, &out, "11-factura-detalle.png");
    ui.global::<Fd>().invoke_back(); ui.global::<Fx>().invoke_back();

    // 12) Ventas + devolución
    mn.invoke_open("sales_history".into()); shot(&window, &out, "12-ventas.png");
    let sh = ui.global::<Sh>();
    sh.invoke_refund(third.clone().into()); shot(&window, &out, "13-devolucion.png");
    sh.set_ask(false); sh.invoke_do_refund(); sync(&state); shot(&window, &out, "14-devolucion-hecha.png");
    sh.invoke_back();

    // 15) Cuadre de caja (opened, with devoluciones and propina del día)
    mn.invoke_open("cash".into());
    let cq = ui.global::<Cq>();
    cq.set_open_amt("1,000".into()); cq.invoke_open_edited("1,000".into()); cq.invoke_do_open();
    cq.invoke_toggle_refunds(); shot(&window, &out, "15-cuadre.png");
    cq.invoke_back();

    // 16) Reportes
    mn.invoke_open("analytics".into()); shot(&window, &out, "16-reportes.png");
    ui.global::<Rp>().invoke_back();

    // 17) Catálogo, editar producto, carpeta
    mn.invoke_open("catalog".into()); shot(&window, &out, "17-catalogo.png");
    let cat = ui.global::<Cat>();
    if let Some(id) = ids.first() { cat.invoke_edit(id.clone().into()); shot(&window, &out, "18-editar-producto.png"); ui.global::<Ei>().invoke_back(); }
    let fid = state.borrow().cats.first().map(|c| c.id.clone());
    if let Some(fid) = fid { cat.invoke_edit_folder(fid.into()); shot(&window, &out, "19-carpeta.png"); ui.global::<Ef>().invoke_back(); }
    cat.invoke_back();

    // 20) Ajustes, impuestos, impresora
    mn.invoke_open("settings".into()); shot(&window, &out, "20-ajustes.png"); ui.global::<St>().invoke_back();
    mn.invoke_open("taxes".into()); shot(&window, &out, "21-impuestos.png"); ui.global::<Tx>().invoke_back();
    mn.invoke_open("printer".into()); shot(&window, &out, "22-impresora.png"); ui.global::<Pr>().invoke_back();

    // 23) Editar a sale inside the hold → POS with the "replacing" banner
    mn.invoke_open("invoices".into()); ui.global::<Fx>().invoke_open(first_sale.into());
    ui.global::<Fd>().invoke_edit(); shot(&window, &out, "23-editar-venta.png");
    pos.invoke_cancel_edit();

    // 30–39) Configurar DGII: the 13-step wizard (direct path: own .p12 certificate), practicing in DEMO
    let wz = ui.global::<Wz>();
    mn.invoke_open("dgii_wizard".into()); shot(&window, &out, "30-dgii-hola.png");
    wz.invoke_next(); wz.set_legal("Mala Noche No! SRL".into()); wz.set_trade("Mala Noche No!".into()); wz.invoke_changed(); shot(&window, &out, "31-dgii-nombre.png");
    wz.invoke_next(); wz.set_rnc("131000002".into()); wz.invoke_changed(); shot(&window, &out, "32-dgii-rnc.png");
    wz.invoke_next(); wz.set_addr("Calle El Conde #105, Zona Colonial, Santo Domingo".into()); wz.set_phone("809 555 1234".into()); wz.invoke_changed();
    wz.invoke_next(); wz.invoke_next(); shot(&window, &out, "33-dgii-firma.png");
    wz.invoke_next();
    state.borrow_mut().wz_pick(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tablet.p12")); sync(&state); shot(&window, &out, "34-dgii-archivo.png");
    wz.invoke_next(); wz.set_pwd("testpass".into()); wz.invoke_changed(); wz.set_help_open(true); shot(&window, &out, "35-dgii-clave-ayuda.png"); wz.set_help_open(false);
    wz.invoke_try_pwd();
    for (t, to) in [(32, "5000"), (34, "500")] { wz.invoke_set_type(t); wz.set_from("1".into()); wz.set_to(to.into()); wz.invoke_changed(); wz.invoke_add_range(); }
    wz.invoke_set_type(31); wz.set_from("1".into()); wz.set_to("200".into()); wz.set_exp("2027-12-31".into()); wz.invoke_changed(); wz.invoke_add_range();
    shot(&window, &out, "36-dgii-numeros.png");
    wz.invoke_next(); shot(&window, &out, "37-dgii-ambiente.png");
    wz.invoke_next();
    { let mut a = state.borrow_mut();
      use cajitard::ecf::transport::FiscalTransport;
      let r = cajitard::ecf::transport::SimulatedTransport.test_connection();
      cajitard::data::repos::set_setting(&a.conn, "dgii.tested.TESTECF", Some("1"))?; a.wz.test = Some(r); }
    sync(&state); shot(&window, &out, "39-dgii-prueba.png");
    wz.invoke_next(); shot(&window, &out, "40-dgii-listo.png");
    wz.invoke_finish();

    ui.global::<Mn>().invoke_back(); pos.invoke_menu(); mn.invoke_open("received_invoices".into()); shot(&window, &out, "38-recibidas-ofv.png"); ui.global::<Ex>().invoke_back();

    // 43) printer with a business logo (the logo also goes on the receipt below)
    state.borrow().save_logo(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/ui/img/logo_fg.png")))?;
    { let a = state.borrow(); let r = a.logo_raster(58, None); assert!(matches!(r, Some(cajitard::print::escpos::Block::Raster { width_px: 256, .. }))); let z = a.logo_raster(58, Some("zpl")); assert!(matches!(z, Some(cajitard::print::escpos::Block::Raster { width_px: 128, .. }))); }
    ui.global::<Mn>().invoke_back(); pos.invoke_menu(); mn.invoke_open("printer".into()); shot(&window, &out, "43-impresora-logo.png"); ui.global::<Pr>().invoke_back();

    // 41–42) a sale after setup: signed right away → receipt with the DGII QR + security code, and the factura detail
    mn.invoke_back(); pos.invoke_back_to_all();
    let ids: Vec<String> = state.borrow().items.iter().map(|i| i.id.clone()).collect();
    for id in ids.iter().take(2) { pos.invoke_tap_tile(1, id.clone().into()); }
    pos.invoke_pay(); ui.global::<Co>().invoke_quick(0); ui.global::<Co>().invoke_finish();
    shot(&window, &out, "41-recibo-qr.png");
    let qsale = state.borrow().last_sale.clone().unwrap_or_default();
    ui.global::<Rcpt>().invoke_new_sale(); pos.invoke_menu(); mn.invoke_open("invoices".into()); ui.global::<Fx>().invoke_open(qsale.into());
    shot(&window, &out, "42-factura-qr.png");
    ui.global::<Fd>().invoke_back(); ui.global::<Fx>().invoke_back(); mn.invoke_back();

    // 43-neto) factura lines without ITBIS: 300 + 250, then subtotal, ITBIS, propina, total
    pos.invoke_back_to_all(); ui.global::<Rcpt>().invoke_new_sale();
    let (id300, id250) = {
        let a = state.borrow();
        let frozen = a.cats.iter().find(|c| c.name == "Frozen").map(|c| c.id.clone());
        let virgen = a.cats.iter().find(|c| c.name.to_ascii_lowercase().contains("alcohol")).map(|c| c.id.clone());
        let i300 = a.items.iter().find(|i| i.price_minor == 30000 && frozen.as_ref().is_some_and(|f| i.category_id.as_ref() == Some(f))).map(|i| i.id.clone());
        let i250 = a.items.iter().find(|i| i.price_minor == 25000 && virgen.as_ref().is_some_and(|f| i.category_id.as_ref() == Some(f))).map(|i| i.id.clone());
        (i300, i250)
    };
    if let (Some(a), Some(b)) = (id300, id250) {
        pos.invoke_tap_tile(1, a.into());
        pos.invoke_tap_tile(1, b.into());
        pos.invoke_pay(); ui.global::<Co>().invoke_quick(0); ui.global::<Co>().invoke_finish();
        let sale = state.borrow().last_sale.clone().unwrap_or_default();
        ui.global::<Rcpt>().invoke_new_sale(); pos.invoke_menu(); mn.invoke_open("invoices".into()); ui.global::<Fx>().invoke_open(sale.into());
        shot(&window, &out, "43-factura-neto.png");
        ui.global::<Fd>().invoke_back(); ui.global::<Fx>().invoke_back(); mn.invoke_back();
    } else {
        anyhow::bail!("expected a Frozen item at 300.00 and a Sin alcohol item at 250.00");
    }

    // 50+) Suscripción (no network: the relay's answer is injected into the store, exactly what a real check would save)
    {
        use cajitard::sub;
        let now = cajitard::core::ids::now_ms();
        let view = |state: &str, period_end: i64, grace: Option<i64>, enforce: bool, pay: bool| serde_json::json!({"state": state, "period_end": period_end, "grace_ends": grace, "enforce": enforce,
            "payments_available": pay, "can_manage": state == "active", "grace_days": 5, "offline_days": 7,
            "prices": {"monthly": {"amount_cents": 100000}, "annual": {"amount_cents": 1000000}, "currency": "dop"}}).to_string();
        let set = |json: String, ok_at: i64| { let mut a = state.borrow_mut(); sub::save_ok(&a.conn, &json, ok_at); a.sub_load(); a.ops.sub.msg = None; a.ops.sub.launch = false; a.ops.sub.busy = false; };
        let goto = |scr: &str| { let mut a = state.borrow_mut(); a.screen = "pos".into(); a.ops.stack.clear(); if scr != "pos" { a.go(scr); } };
        pos.invoke_back_to_all(); ui.global::<Rcpt>().invoke_new_sale();
        let d = sub::DAY;
        // grace running: "5 DÍAS" (4 days and a half left, a started day counts)
        set(view("past_due", now - d, Some(now + 4 * d + d / 2), true, true), now);
        goto("menu"); sync(&state); shot(&window, &out, "desktop-sub-1-menu.png");
        goto("sub"); sync(&state); shot(&window, &out, "desktop-sub-6-banner-rojo-suscripcion.png");
        goto("pos"); sync(&state); shot(&window, &out, "desktop-sub-5-banner-rojo-ventas.png");
        { let mut a = state.borrow_mut(); a.ops.sub.launch = true; } sync(&state); shot(&window, &out, "desktop-sub-7-aviso-al-abrir.png");
        { let mut a = state.borrow_mut(); a.ops.sub.launch = false; }
        // Mis facturas: the compact folder row on Suscripción, then the list (one row per paid charge) and the empty state
        set(view("active", now + 20 * d, None, false, true), now); goto("sub"); sync(&state); shot(&window, &out, "desktop-misfacturas-1-carpeta.png");
        { let mut a = state.borrow_mut(); let t0 = now - 70 * d; let row = |n: i64, at: i64| serde_json::json!({"id": format!("hp:{n}"), "number": format!("CP-{n:06}"), "paid_at": at, "period_start": at, "period_end": at + 30 * d, "amount_cents": 100000, "base_cents": 84746, "itbis_cents": 15254, "interval": "monthly"});
          a.ops.sub.invoices = sub::parse_invoices(&serde_json::json!({"invoices": [row(1, t0), row(2, t0 + 30 * d), row(3, t0 + 60 * d)]}).to_string()).unwrap(); a.go("sub_invoices"); }
        sync(&state); shot(&window, &out, "desktop-misfacturas-2-lista.png");
        { let mut a = state.borrow_mut(); a.ops.sub.invoices.clear(); } sync(&state); shot(&window, &out, "desktop-misfacturas-3-vacia.png");
        // never paid (enforcement off)
        set(view("none", 0, None, false, true), now); goto("sub"); sync(&state); shot(&window, &out, "desktop-sub-2-suscripcion-sin-pagar.png");
        set(view("active", now + 20 * d, None, false, true), now); goto("sub"); sync(&state); shot(&window, &out, "desktop-sub-3-suscripcion-activa.png");
        set(view("free", 0, None, true, true), now); goto("sub"); sync(&state); shot(&window, &out, "desktop-sub-4-gratis-para-siempre.png");
        // blocked at 0 days: pressing Cobrar shows the red screen (a new sale), nothing else changes
        set(view("past_due", now - 6 * d, Some(now - d), true, true), now); goto("pos");
        let ids: Vec<String> = state.borrow().items.iter().map(|i| i.id.clone()).collect();
        if let Some(id) = ids.first() { pos.invoke_tap_tile(1, id.clone().into()); }
        pos.invoke_pay(); sync(&state); shot(&window, &out, "desktop-sub-8-bloqueo-0-dias.png");
        // paid but the app could not verify for more than 7 days
        set(view("active", now + 20 * d, None, true, true), now - 8 * d); goto("subblock"); sync(&state); shot(&window, &out, "desktop-sub-9-bloqueo-sin-internet.png");
        state.borrow_mut().clear_cart(); goto("pos");
        set(view("free", 0, None, true, true), now); sync(&state);
    }

    // 60) in-app update prompt (a newer version is known, empty sales screen)
    { { let mut a = state.borrow_mut(); a.screen = "pos".into(); a.ops.stack.clear(); a.upd_found(cajitard::update::Entry { version_name: "0.5.3".into(), url: "https://example.invalid/x.dmg".into(), sha256: "0".repeat(64), size: 1, notes: String::new() }); }
      sync(&state); shot(&window, &out, "desktop-update-1-nueva-version.png");
      { let mut a = state.borrow_mut(); a.upd_later(); } sync(&state); }

    // 61) folders end to end through the real UI callbacks: "+" chooser -> new folder -> name -> create -> rename -> delete; and the photo picker callback
    { { let mut a = state.borrow_mut(); a.screen = "pos".into(); a.ops.stack.clear(); a.sel = None; a.ops.sub.busy = false; }
      sync(&state); shot(&window, &out, "folder-1-pos.png");
      let n0 = state.borrow().cats.len();
      pos.invoke_add_new(); assert!(pos.get_chooser(), "chooser must open"); shot(&window, &out, "folder-2-elegir.png");
      pos.set_chooser(false); pos.invoke_new_folder(); assert_eq!(state.borrow().screen, "folder");
      let ef = ui.global::<Ef>(); ef.set_name("Postres".into()); shot(&window, &out, "folder-3-nueva.png");
      ef.invoke_save(); assert_eq!(state.borrow().cats.len(), n0 + 1, "folder created"); assert_eq!(state.borrow().screen, "pos"); shot(&window, &out, "folder-4-creada.png");
      pos.invoke_edit_folder(); assert_eq!(state.borrow().screen, "folder"); assert_eq!(ef.get_name().as_str(), "Postres"); ef.set_name("Dulces".into()); ef.invoke_set_art(2); ef.invoke_save();
      assert!(state.borrow().cats.iter().any(|c| c.name == "Dulces"), "folder renamed"); shot(&window, &out, "folder-5-renombrada.png");
      pos.invoke_edit_folder(); ef.set_ask_delete(true); shot(&window, &out, "folder-6-borrar.png"); ef.invoke_do_delete();
      assert_eq!(state.borrow().cats.len(), n0, "folder deleted"); assert_eq!(state.borrow().screen, "pos"); shot(&window, &out, "folder-7-borrada.png");
      // photo picker: a callback that answers with a real file ends in a saved, resized jpg on the product
      let src = tmp.join("foto-grande.png"); image::RgbImage::from_fn(1600, 1000, |x, y| image::Rgb([(x % 255) as u8, (y % 255) as u8, 80])).save(&src).unwrap();
      let id = state.borrow().items[0].id.clone(); cat.invoke_edit(id.into()); assert_eq!(state.borrow().screen, "item");
      { let a = state.borrow(); let r = a.save_photo(&src, "t").unwrap(); drop(a); state.borrow_mut().ops.ei.as_mut().unwrap().image = Some(r); }
      sync(&state); shot(&window, &out, "foto-1-producto-con-foto.png"); ui.global::<Ei>().invoke_back(); sync(&state); }

    // 9) English
    pos.invoke_toggle_lang(); pos.invoke_back_to_all();
    shot(&window, &out, "09-english.png");
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}
