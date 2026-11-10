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

const W: u32 = 1280;
const H: u32 = 800;

fn shot(window: &MinimalSoftwareWindow, out: &Path, name: &str) {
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
    window.set_size(PhysicalSize::new(W, H));
    slint::platform::set_platform(Box::new(Headless { window: window.clone() })).unwrap();

    let tmp = std::env::temp_dir().join(format!("cajitard-screens-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let state = Rc::new(RefCell::new(App::with_conn(db::open_memory()?, &tmp)?));
    let ui = AppWindow::new()?;
    app::wire(&ui, state.clone(), Rc::new(|| None), Rc::new(|_: &str| {}));
    let sync = |s: &Rc<RefCell<App>>| s.borrow_mut().sync(&ui);
    ui.show()?;

    // 0) first run: empty catalog
    sync(&state); shot(&window, &out, "00-primer-uso.png");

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

    // 8) English
    ui.global::<Ab>().invoke_back(); ui.global::<Mn>().invoke_back(); pos.invoke_toggle_lang(); pos.invoke_back_to_all();
    shot(&window, &out, "09-english.png");
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}
