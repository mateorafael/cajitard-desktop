// Hide the console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
use cajitard::app::{self, App};
use cajitard::ui::AppWindow;
use slint::ComponentHandle;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("CAJITARD_DATA") { return d.into(); }
    directories::ProjectDirs::from("do", "CajitaRD", "CajitaRD").map(|p| p.data_dir().to_path_buf()).unwrap_or_else(|| PathBuf::from("CajitaRD"))
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    // `--self-test`: no window; migrates a throwaway DB, runs a sale end to end and exits 0 (used by CI and install checks).
    if args.iter().any(|a| a == "--self-test" || a == "--version") {
        let tmp = std::env::temp_dir().join(format!("cajitard-selftest-{}", std::process::id()));
        let mut a = App::with_conn(cajitard::data::db::open_memory()?, &tmp)?;
        cajitard::data::repos::load_demo(&mut a.conn)?; a.reload()?;
        let id = a.items[0].id.clone(); a.add_item(&id, 1000); if let Some(k) = a.cart.first().map(|l| l.key.clone()) { a.set_line_tax(&k, cajitard::core::cart::TaxClass::ItbisStandard); } a.start_checkout(); a.quick(0);
        let sale = a.finish()?;
        let (txt, _) = a.receipt_text();
        let _ = std::fs::remove_dir_all(&tmp);
        anyhow::ensure!(txt.contains("TOTAL") && !sale.is_empty(), "self-test failed");
        println!("CajitaRD {} OK", app::VERSION);
        return Ok(());
    }
    let dir = data_dir();
    let state = Rc::new(RefCell::new(App::open(&dir)?));
    // `cajitard --import catalogo.zip` (also: double-click a .zip "Abrir con CajitaRD").
    if let Some(p) = args.iter().skip(1).find(|a| a.to_lowercase().ends_with(".zip")) {
        let mut a = state.borrow_mut();
        a.toast = match a.import_zip(std::path::Path::new(p)) { Ok(r) => format!("{} / {}", r.added + r.updated, r.folders_total), Err(e) => e.to_string() };
    }
    let ui = AppWindow::new()?;
    let plat = app::Plat { pick_zip: Rc::new(pick_zip), copy: Rc::new(copy_text), pick_image: Rc::new(pick_image), save_file: Rc::new(save_file), pick_p12: Rc::new(pick_p12), pick_backup: Rc::new(pick_backup) };
    app::wire(&ui, state.clone(), plat);
    state.borrow_mut().sub_load();
    state.borrow_mut().sub_check(false); // launch check (red prompt if the countdown is running)
    state.borrow_mut().start_background(); // e-CF worker + relay (threads with their own DB connection)
    state.borrow_mut().sync(&ui);
    app::check_updates(&state, &ui.as_weak(), false); // silent check at launch
    ui.run()?;
    Ok(())
}

// Native dialogs (rfd). Async + spawn_local: never block inside a UI callback (macOS re-enters the event loop and the app freezes).
#[cfg(feature = "desktop")]
fn dialog(d: rfd::AsyncFileDialog, cb: app::Pick) { let _ = slint::spawn_local(async move { cb(d.pick_file().await.map(|h| h.path().to_path_buf())); }); }
#[cfg(feature = "desktop")]
fn pick_zip(cb: app::Pick) { dialog(rfd::AsyncFileDialog::new().set_title("CajitaRD — catálogo .zip").add_filter("Catálogo CajitaRD", &["zip"]), cb) }
#[cfg(feature = "desktop")]
fn pick_p12(cb: app::Pick) { dialog(rfd::AsyncFileDialog::new().set_title("CajitaRD — firma digital (.p12 / .pfx)").add_filter("Certificado", &["p12", "pfx", "P12", "PFX"]), cb) }
#[cfg(feature = "desktop")]
fn pick_image(cb: app::Pick) {
    dialog(rfd::AsyncFileDialog::new().set_title("CajitaRD — foto").add_filter("Fotos", &["jpg", "jpeg", "png", "webp", "JPG", "JPEG", "PNG", "WEBP"]), cb)
}
#[cfg(feature = "desktop")]
fn save_file(name: &str, cb: app::Pick) {
    let ext = name.rsplit('.').next().unwrap_or("").to_string();
    // Respaldo goes to Descargas like on Android; everything else to Documentos.
    let docs = directories::UserDirs::new().and_then(|u| if ext == "cajita" { u.download_dir() } else { u.document_dir() }.map(|d| d.to_path_buf()));
    let mut d = rfd::AsyncFileDialog::new().set_title("CajitaRD — guardar").set_file_name(name).add_filter(ext.to_uppercase(), &[ext.as_str()]);
    if let Some(p) = docs { d = d.set_directory(p); }
    let _ = slint::spawn_local(async move { cb(d.save_file().await.map(|h| h.path().to_path_buf())); });
}
#[cfg(feature = "desktop")]
fn pick_backup(cb: app::Pick) { dialog(rfd::AsyncFileDialog::new().set_title("CajitaRD — respaldo (.cajita)").add_filter("Respaldo CajitaRD", &["cajita"]).add_filter("*", &["*"]), cb) }
#[cfg(not(feature = "desktop"))]
fn pick_backup(cb: app::Pick) { cb(None) }
#[cfg(not(feature = "desktop"))]
fn pick_zip(cb: app::Pick) { cb(None) }
#[cfg(not(feature = "desktop"))]
fn pick_p12(cb: app::Pick) { cb(None) }
#[cfg(not(feature = "desktop"))]
fn pick_image(cb: app::Pick) { cb(None) }
#[cfg(not(feature = "desktop"))]
fn save_file(name: &str, cb: app::Pick) { cb(Some(std::env::temp_dir().join(name))) }

#[cfg(feature = "desktop")]
fn copy_text(t: &str) { if let Ok(mut c) = arboard::Clipboard::new() { let _ = c.set_text(t.to_string()); } }
#[cfg(not(feature = "desktop"))]
fn copy_text(_t: &str) {}
