//! Opciones → Respaldo and Buscar actualizaciones (Android UpdateUi.kt BackupScreen / UpdatesScreen).
use super::*;
use crate::data::backup::{self, Check};

impl App {
    /// "Guardar respaldo": one .cajita file with everything (asks where; Documentos by default).
    pub fn backup_export_to(&mut self, dest: &Path) {
        self.ops.bk_msg = Some(match backup::export(&self.conn, dest) { Ok(()) => (self.t("backup_saved"), true), Err(_) => (self.t("backup_failed"), false) });
    }
    /// "Sí, recuperar": validates the file, then replaces everything in this caja with it.
    pub fn backup_restore_from(&mut self, src: &Path) {
        self.relay_stop();
        let r = backup::restore(&mut self.conn, src, backup::schema_version());
        self.ops.bk_msg = Some(match r {
            Ok(Check::Ok) => { self.cart.clear(); self.sel = None; self.images.clear(); let _ = self.reload(); (self.t("backup_done"), true) }
            Ok(Check::TooNew) => (self.t("backup_too_new"), false),
            Ok(Check::NotABackup) => (self.t("backup_bad"), false),
            Err(_) => (self.t("backup_failed"), false),
        });
        self.relay_start();
    }
    pub fn sync_more(&self, ui: &AppWindow) {
        let bk = ui.global::<Bk>();
        bk.set_ask(self.ops.bk_pending.is_some());
        bk.set_msg(ss(self.ops.bk_msg.as_ref().map(|m| m.0.clone()).unwrap_or_default())); bk.set_msg_ok(self.ops.bk_msg.as_ref().is_some_and(|m| m.1));
        let ud = ui.global::<Ud>();
        ud.set_current(ss(i18n::fmt(&self.t("upd_current"), &[VERSION])));
        ud.set_checking(self.ops.upd_checking); ud.set_result(self.ops.upd_result);
        ud.set_has_new(self.update.is_some());
        ud.set_version_line(ss(self.update.as_ref().map(|e| i18n::fmt(&self.t("upd_version"), &[&e.version_name, VERSION])).unwrap_or_default()));
        let notes: Vec<SharedString> = self.update.as_ref().map(|e| e.notes.split(['·', '\n']).map(str::trim).filter(|n| !n.is_empty()).take(6).map(ss).collect()).unwrap_or_default();
        ud.set_notes(model(notes));
        ud.set_busy(self.ops.upd.busy); ud.set_status(ss(&self.ops.upd.status)); ud.set_error(ss(self.ops.upd.err.map(|k| self.t(k)).unwrap_or_default()));
        ud.set_cart_busy(!self.cart.is_empty());
    }
}

pub fn wire(ui: &AppWindow, app: Rc<RefCell<App>>, plat: Plat) {
    let w = ui.as_weak();
    macro_rules! on {
        ($global:ty, $setter:ident, |$a:ident| $body:block) => {{
            let app = app.clone(); let w = w.clone();
            ui.global::<$global>().$setter(move || { let ui = w.unwrap(); { let mut $a = app.borrow_mut(); $body; } let mut s = app.borrow_mut(); s.sync(&ui); });
        }};
    }
    on!(Bk, on_back, |a| { a.ops.bk_pending = None; a.back(); });
    { let (sv, app2, w2) = (plat.save_file.clone(), app.clone(), w.clone()); ui.global::<Bk>().on_export(move || {
        let name = backup::suggested_name(&chrono::Local::now().format("%Y-%m-%d-%H%M").to_string());
        let _ = (&app2, &w2);
        sv(&name, Box::new(move |f| { if let Some(f) = f { dgii::post(move |a| a.backup_export_to(&f)); } }));
    }); }
    { let (pk, app2, w2) = (plat.pick_backup.clone(), app.clone(), w.clone()); ui.global::<Bk>().on_import(move || {
        let _ = (&app2, &w2);
        pk(Box::new(move |f| { if let Some(f) = f { dgii::post(move |a| { a.ops.bk_msg = None; a.ops.bk_pending = Some(f); }); } }));
    }); }
    on!(Bk, on_no, |a| { a.ops.bk_pending = None; });
    on!(Bk, on_yes, |a| { if let Some(f) = a.ops.bk_pending.take() { a.backup_restore_from(&f); } });
    on!(Ud, on_back, |a| { a.back(); });
    { let (app2, w2) = (app.clone(), w.clone()); ui.global::<Ud>().on_check_now(move || {
        { let mut a = app2.borrow_mut(); a.ops.upd_checking = true; a.ops.upd_result = 0; if let Some(ui) = w2.upgrade() { a.sync(&ui); } }
        check_updates(&app2, &w2, true);
    }); }
    on!(Ud, on_update_now, |a| { if a.cart.is_empty() { a.ops.upd.dismissed = false; a.upd_now(); } });
}
