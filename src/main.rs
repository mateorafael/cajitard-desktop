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
    let dir = data_dir();
    let state = Rc::new(RefCell::new(App::open(&dir)?));
    // `cajitard --import catalogo.zip` (also: double-click a .zip "Abrir con CajitaRD").
    if let Some(p) = args.iter().skip(1).find(|a| a.to_lowercase().ends_with(".zip")) {
        let mut a = state.borrow_mut();
        a.toast = match a.import_zip(std::path::Path::new(p)) { Ok(r) => format!("{} / {}", r.added + r.updated, r.folders_total), Err(e) => e.to_string() };
    }
    let ui = AppWindow::new()?;
    let pick: Rc<dyn Fn() -> Option<PathBuf>> = Rc::new(pick_zip);
    let copy: Rc<dyn Fn(&str)> = Rc::new(copy_text);
    app::wire(&ui, state.clone(), pick, copy);
    state.borrow_mut().sync(&ui);
    app::check_updates(&state, &ui.as_weak(), false); // silent check at launch
    ui.run()?;
    Ok(())
}

#[cfg(feature = "desktop")]
fn pick_zip() -> Option<PathBuf> {
    rfd::FileDialog::new().set_title("CajitaRD — catálogo .zip").add_filter("Catálogo CajitaRD", &["zip"]).pick_file()
}
#[cfg(not(feature = "desktop"))]
fn pick_zip() -> Option<PathBuf> { None }

#[cfg(feature = "desktop")]
fn copy_text(t: &str) { if let Ok(mut c) = arboard::Clipboard::new() { let _ = c.set_text(t.to_string()); } }
#[cfg(not(feature = "desktop"))]
fn copy_text(_t: &str) {}
