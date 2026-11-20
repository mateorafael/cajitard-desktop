//! In-app update ("Actualizar ahora"): download -> sha256 check against desktop.json -> install -> restart.
//! Never interrupts a sale: the prompt shows only on the sales screen with an empty cart.
use super::*;
use crate::update::{self, NotInstalled, VerifyError};
use std::path::PathBuf;

#[derive(Default)]
pub struct UpdState {
    pub dismissed: bool,
    pub busy: bool,
    pub status: String,
    /// i18n key of the last error
    pub err: Option<&'static str>,
    /// downloaded AND verified, waiting for the current sale to finish
    pub ready: Option<PathBuf>,
}

impl App {
    /// A newer version is known; resets "Ahora no" when it is a different version than the one dismissed.
    pub fn upd_found(&mut self, e: update::Entry) {
        if self.update.as_ref().map(|o| o.version_name != e.version_name).unwrap_or(true) { self.ops.upd = UpdState::default(); }
        self.update = Some(e);
    }
    pub fn upd_visible(&self) -> bool {
        self.update.is_some() && !self.ops.upd.dismissed && (self.ops.upd.busy || (self.screen == "pos" && self.cart.is_empty() && !self.ops.sub.launch))
    }
    pub fn upd_later(&mut self) { if !self.ops.upd.busy { self.ops.upd.dismissed = true; } }

    /// "Actualizar ahora" (also Menú → Buscar actualizaciones when one is waiting).
    pub fn upd_now(&mut self) {
        let Some(e) = self.update.clone() else { return };
        if self.ops.upd.busy { return; }
        self.ops.upd.err = None;
        if let Some(p) = self.ops.upd.ready.clone() { self.upd_install(&p, &e); return; }
        self.ops.upd.busy = true; self.ops.upd.status = i18n::fmt(&self.t("upd_dl_desktop"), &["0%"]);
        let dir = std::env::temp_dir().join("CajitaRD-update");
        let lang = self.lang.clone();
        std::thread::spawn(move || {
            let mut last = 101u64;
            let r = update::download(&e, &dir, &mut |done, total| {
                let pct = if total > 0 { done * 100 / total } else { 0 };
                if pct != last && (pct % 5 == 0 || pct == 100) { last = pct; let l = lang.clone(); super::dgii::post(move |a| { a.ops.upd.status = i18n::fmt(&i18n::t(&l, "upd_dl_desktop"), &[&format!("{pct}%")]); }); }
            });
            super::dgii::post(move |a| a.upd_downloaded(r, e));
        });
    }
    pub(crate) fn upd_downloaded(&mut self, r: anyhow::Result<PathBuf>, e: update::Entry) {
        match r {
            Err(x) => { self.ops.upd.busy = false; self.ops.upd.status.clear(); self.ops.upd.err = Some(if x.downcast_ref::<VerifyError>().is_some() { "upd_err_verify_desktop" } else { "upd_err_dl_desktop" }); }
            Ok(p) => {
                if !self.cart.is_empty() { self.ops.upd.busy = false; self.ops.upd.status.clear(); self.ops.upd.ready = Some(p); self.ops.upd.err = Some("upd_finish_sale"); }
                else { self.upd_install(&p, &e); }
            }
        }
    }
    /// Re-checks the sha256 right before installing (a file that sat on disk is never trusted), then hands over to the platform helper and quits.
    fn upd_install(&mut self, p: &std::path::Path, e: &update::Entry) {
        if !self.cart.is_empty() { self.ops.upd.ready = Some(p.to_path_buf()); self.ops.upd.err = Some("upd_finish_sale"); return; }
        if update::verify(p, &e.sha256).is_err() { let _ = std::fs::remove_file(p); self.ops.upd = UpdState { err: Some("upd_err_verify_desktop"), ..Default::default() }; return; }
        match update::install_and_restart(p) {
            Ok(()) => { self.ops.upd.busy = true; self.ops.upd.status = self.t("upd_installing_desktop"); let _ = slint::invoke_from_event_loop(|| { let _ = slint::quit_event_loop(); }); }
            Err(x) if x.downcast_ref::<NotInstalled>().is_some() => { update::open_url(&e.url); self.ops.upd = UpdState { dismissed: true, ..Default::default() }; self.toast = i18n::fmt(&self.t("upd_downloading_desktop"), &[&e.version_name]); }
            Err(_) => { self.ops.upd.busy = false; self.ops.upd.status.clear(); self.ops.upd.err = Some("upd_err_install_desktop"); }
        }
    }

    pub fn sync_upd(&self, ui: &AppWindow) {
        let up = ui.global::<Up>(); let st = &self.ops.upd;
        up.set_show(self.upd_visible());
        up.set_busy(st.busy);
        up.set_body(ss(self.update.as_ref().map(|e| i18n::fmt(&self.t("upd_new_body"), &[&e.version_name])).unwrap_or_default()));
        up.set_status(ss(&st.status));
        up.set_error(ss(st.err.map(|k| self.t(k)).unwrap_or_default()));
    }
}

pub fn wire(ui: &AppWindow, app: Rc<RefCell<App>>) {
    let w = ui.as_weak();
    macro_rules! on {
        ($setter:ident, |$a:ident| $body:block) => {{
            let app = app.clone(); let w = w.clone();
            ui.global::<Up>().$setter(move || {
                { let mut $a = app.borrow_mut(); $body; }
                if let Some(ui) = w.upgrade() { app.borrow_mut().sync(&ui); }
            });
        }};
    }
    on!(on_now, |a| { a.upd_now(); });
    on!(on_later, |a| { a.upd_later(); });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(v: &str, sha: &str) -> update::Entry { update::Entry { version_name: v.into(), url: "https://x/y.dmg".into(), sha256: sha.into(), size: 3, notes: String::new() } }
    fn app() -> App {
        let tmp = std::env::temp_dir().join(format!("cajitard-updtest-{}-{}", std::process::id(), ids::uuid_v7()));
        let mut a = App::with_conn(crate::data::db::open_memory().unwrap(), &tmp).unwrap();
        repos::load_demo(&mut a.conn).unwrap(); a.reload().unwrap(); a
    }
    #[test] fn prompt_never_interrupts_a_sale_and_ahora_no_sticks_until_a_newer_version() {
        let mut a = app();
        assert!(!a.upd_visible());                                   // nothing newer known
        a.upd_found(entry("0.5.2", "00")); assert!(a.upd_visible());  // empty cart on the sales screen
        let id = a.items[0].id.clone(); a.add_item(&id, 1000); assert!(!a.upd_visible());   // a sale in progress
        a.clear_cart(); assert!(a.upd_visible());
        a.screen = "menu".into(); assert!(!a.upd_visible()); a.screen = "pos".into();
        a.upd_later(); assert!(!a.upd_visible());
        a.upd_found(entry("0.5.2", "00")); assert!(!a.upd_visible()); // same version: stays dismissed
        a.upd_found(entry("0.5.3", "00")); assert!(a.upd_visible());  // a newer one asks again
    }
    #[test] fn failed_verification_installs_nothing_and_a_sale_in_progress_waits() {
        let mut a = app(); a.upd_found(entry("0.5.2", "00")); a.ops.upd.busy = true;
        a.upd_downloaded(Err(VerifyError.into()), entry("0.5.2", "00"));
        assert!(!a.ops.upd.busy); assert_eq!(a.ops.upd.err, Some("upd_err_verify_desktop")); assert!(a.ops.upd.ready.is_none());
        a.ops.upd.busy = true; a.upd_downloaded(Err(anyhow::anyhow!("dns")), entry("0.5.2", "00")); assert_eq!(a.ops.upd.err, Some("upd_err_dl_desktop"));
        // a downloaded file whose bytes changed on disk is re-checked and deleted before any install
        let d = std::env::temp_dir().join(format!("cajita-updui-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap();
        let f = d.join("x.dmg"); std::fs::write(&f, b"evil").unwrap();
        a.upd_install(&f, &entry("0.5.2", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert!(!f.exists()); assert_eq!(a.ops.upd.err, Some("upd_err_verify_desktop")); assert!(!a.ops.upd.busy);
        // downloaded fine but a sale is open: kept for later, with the "termina la venta" message
        let f2 = d.join("y.dmg"); std::fs::write(&f2, b"abc").unwrap();
        let id = a.items[0].id.clone(); a.add_item(&id, 1000);
        a.upd_downloaded(Ok(f2.clone()), entry("0.5.2", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        assert_eq!((a.ops.upd.ready.clone(), a.ops.upd.err, a.ops.upd.busy), (Some(f2), Some("upd_finish_sale"), false));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn copy_is_what_rafael_asked() {
        let a = app(); assert_eq!((a.t("upd_new_title"), a.t("upd_now")), ("Hay una nueva versión".to_string(), "Actualizar ahora".to_string()));
    }
}
