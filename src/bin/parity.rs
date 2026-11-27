//! Side-by-side parity shots: the same data and steps as the Android ParityShotsTest (p00…p29), one PNG per screen.
//! Usage: parity [out_dir]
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
    let out = PathBuf::from(args.get(1).cloned().unwrap_or_else(|| "screens/parity".into()));
    std::fs::create_dir_all(&out)?;
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    window.set_size(PhysicalSize::new(wh().0, wh().1));
    slint::platform::set_platform(Box::new(Headless { window: window.clone() })).unwrap();
    let tmp = std::env::temp_dir().join(format!("cajitard-parity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let state = Rc::new(RefCell::new(App::with_conn(db::open_memory()?, &tmp)?));
    let ui = AppWindow::new()?;
    app::wire(&ui, state.clone(), app::Plat::headless());
    let sync = |s: &Rc<RefCell<App>>| s.borrow_mut().sync(&ui);
    ui.show()?;
    let shot = |n: &str| { state.borrow_mut().sync(&ui); shot(&window, &out, &format!("{n}.png")); };
    let home = || { state.borrow_mut().home(); };
    let mn = ui.global::<Mn>();
    let open = |k: &str| { home(); mn.invoke_open(k.into()); };

    sync(&state); shot("p00-inicio-vacio");
    { let mut a = state.borrow_mut(); cajitard::data::repos::load_demo(&mut a.conn)?; a.reload()?; a.set_tip(true)?; }
    shot("p01-venta-carpetas");
    let pos = ui.global::<Pos>();
    let (bebidas, cafe, refresco): (String, String, String) = { let a = state.borrow(); (a.cats.iter().find(|c| c.name == "Bebidas").unwrap().id.clone(),
        a.items.iter().find(|i| i.name == "Café").unwrap().id.clone(), a.items.iter().find(|i| i.name == "Refresco").unwrap().id.clone()) };
    pos.invoke_select_tab(bebidas.clone().into());
    for id in [&cafe, &cafe, &refresco] { pos.invoke_tap_tile(1, id.clone().into()); }
    shot("p02-carpeta-y-carrito");
    {
        let keys: Vec<String> = state.borrow().cart.iter().map(|l| l.key.clone()).collect();
        if let Some(k) = keys.get(0) { pos.invoke_set_line_tax(k.clone().into(), 1); }
        if let Some(k) = keys.get(1) { pos.invoke_set_line_tax(k.clone().into(), 2); }
        sync(&state);
    }
    shot("p02b-carrito-mixto");
    pos.invoke_tap_tile(3, "".into()); shot("p03-otro-monto"); ui.global::<Oa>().set_open(false);
    pos.invoke_pay(); shot("p04-cobrar");
    { let co = ui.global::<Co>(); co.invoke_method_picked("CARD".into()); co.set_more(true); co.set_split_amt("20".into()); co.invoke_split(); shot("p04b-tarjeta-parte");
      co.set_ref_help(true); shot("p04c-voucher-ayuda"); co.set_ref_help(false);
      co.invoke_remove_payment(0); co.invoke_method_picked("CASH".into()); co.set_more(false); }
    ui.global::<Co>().invoke_quick(3); ui.global::<Co>().invoke_finish(); shot("p05-recibo");
    let sale = state.borrow().last_sale.clone().unwrap_or_default();
    ui.global::<Rcpt>().invoke_new_sale();
    home(); pos.invoke_menu(); shot("p06-opciones");
    mn.invoke_open("invoices".into()); shot("p07-facturas");
    ui.global::<Fx>().invoke_open(sale.clone().into()); shot("p08-factura-detalle");
    for (k, n) in [("sales_history", "p09-ventas"), ("cash", "p10-cuadre"), ("analytics", "p11-reportes"), ("catalog", "p12-catalogo")] { open(k); shot(n); }
    ui.global::<Cat>().invoke_edit(cafe.clone().into()); shot("p13-editar-producto");
    let first = state.borrow().cats.first().map(|c| c.id.clone()).unwrap();
    home(); mn.invoke_open("catalog".into()); ui.global::<Cat>().invoke_edit_folder(first.into()); shot("p14-carpeta");
    for (k, n) in [("settings", "p15-ajustes"), ("taxes", "p16-impuestos"), ("printer", "p17-impresora"), ("dgii_wizard", "p18-dgii-hola"), ("help", "p19-ayuda"),
        ("upd_menu", "p20-actualizaciones"), ("backup_title", "p21-respaldo"), ("stock", "p22-inventario"), ("ecf_queue", "p23-envios-dgii"), ("received_invoices", "p24-recibidas"),
        ("sub_title", "p25-suscripcion")] { open(k); { let mut a = state.borrow_mut(); a.ops.sub.busy = false; } shot(n); }
    ui.global::<Sb>().invoke_start(); shot("p26-suscribirse-1");
    home(); { let _ = state.borrow_mut().edit_sale(&sale); } shot("p27-editar-venta"); pos.invoke_cancel_edit();
    home(); { let mut a = state.borrow_mut(); a.sel = None; } pos.invoke_toggle_lang(); shot("p28-english");
    pos.invoke_menu(); shot("p29-menu-en");
    // cart line dialog + weight dialog (Android LineDialog / ItemDialog)
    home(); pos.invoke_toggle_lang(); { let mut a = state.borrow_mut(); a.sel = None; a.clear_cart(); }
    pos.invoke_tap_tile(1, cafe.clone().into()); let k = state.borrow().cart[0].key.clone(); pos.invoke_edit_line(k.into());
    ui.global::<Ld>().invoke_pick(1); shot("p30-linea"); ui.global::<Ld>().invoke_ok();
    { let mut a = state.borrow_mut(); let mut q = a.items.iter().find(|i| i.id == cafe).unwrap().clone();
      q.id = "qa-bulk".into(); q.name = "Queso".into(); q.kind = "BULK".into(); q.unit = "LB".into(); q.price_minor = 25000;
      cajitard::data::repos::upsert_item(&a.conn, &q)?; a.reload()?; a.sel = Some(bebidas.clone()); }
    pos.invoke_tap_tile(1, "qa-bulk".into()); shot("p31-peso");
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}
