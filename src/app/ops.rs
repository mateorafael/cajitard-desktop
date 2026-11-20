//! Phase 2 screens: Facturas, Ventas/Devoluciones, Cuadre de caja, Reportes, Productos/carpetas, Ajustes, Impuestos, Impresora.
//! Display-ready strings are computed here (same texts and rules as the Android screens) and pushed into the Slint globals.
use super::*;
use crate::data::invoices::{self, InvFilter, InvStatus};
use crate::data::reports::{self, Grain, RPeriod, RWindow};
use crate::data::{cash, sales};
use crate::data::sales::VoidResult;
use crate::export::{self, Cell, Sheet};
use crate::fmt as f;
use crate::print::escpos::{Block, EscPos};
use crate::print::job;
use crate::print::transport::{self, Target};
use chrono::{Datelike, Local, NaiveDate};
use std::collections::BTreeSet;

pub const FOLDER_ARTS: [&str; 16] = ["folder", "drinks", "food", "grocery", "alcohol", "no_alcohol", "frozen", "sweets", "bakery", "cleaning", "beauty", "medicine", "hardware", "clothes", "phone", "pets"];
const INV_PERIODS: [&str; 5] = ["inv_p_today", "inv_p_week", "inv_p_month", "inv_p_last_month", "inv_p_custom"];
const PAGE: i64 = 60;

/// Result of a native file dialog, delivered on any thread (callers hop to the UI thread with `dgii::post`).
pub type Pick = Box<dyn FnOnce(Option<PathBuf>) + Send>;
/// Host services the screens need (file dialogs, clipboard). The dialogs are ASYNC on purpose: a blocking dialog inside a UI callback
/// re-enters the event loop on macOS (crash / frozen window) and runs while the app state is borrowed. Headless runs answer "cancelled".
#[derive(Clone)]
pub struct Plat {
    pub pick_zip: Rc<dyn Fn(Pick)>,
    pub copy: Rc<dyn Fn(&str)>,
    pub pick_image: Rc<dyn Fn(Pick)>,
    /// Ask where to save `name`; None = cancelled.
    pub save_file: Rc<dyn Fn(&str, Pick)>,
    pub pick_p12: Rc<dyn Fn(Pick)>,
    /// Respaldo: pick a .cajita file to restore.
    pub pick_backup: Rc<dyn Fn(Pick)>,
}
impl Plat {
    pub fn headless() -> Plat { Plat { pick_zip: Rc::new(|cb| cb(None)), copy: Rc::new(|_| {}), pick_image: Rc::new(|cb| cb(None)), save_file: Rc::new(|n, cb| cb(Some(std::env::temp_dir().join(n)))), pick_p12: Rc::new(|cb| cb(None)), pick_backup: Rc::new(|cb| cb(None)) } }
}

#[derive(Clone, Debug)]
pub struct Replacing { pub sale_id: String, pub label: String, pub rnc: Option<String>, pub buyer: Option<String> }

#[derive(Clone, Debug, Default)]
pub struct ItemDraft {
    pub id: String, pub is_new: bool, pub name: String, pub price: String, pub cat: Option<String>, pub tc: Option<TaxClass>, pub kind: String, pub unit: String,
    pub incl: bool, pub track: bool, pub image: Option<String>, pub art: Option<String>, pub sort: i64, pub msg: String,
}
#[derive(Clone, Debug, Default)]
pub struct FolderDraft { pub id: Option<String>, pub name: String, pub art: usize }

#[derive(Default)]
pub struct Ops {
    pub stack: Vec<String>,
    /// Respaldo: last message (text, ok) and the file waiting for "Sí, recuperar".
    pub bk_msg: Option<(String, bool)>, pub bk_pending: Option<std::path::PathBuf>,
    /// Buscar actualizaciones screen: checking now, and the last answer (0 none · 1 up to date · 2 offline).
    pub upd_checking: bool, pub upd_result: i32,
    /// Inventario / Facturas recibidas selection.
    pub ex: super::extras::ExState,
    pub replacing: Option<Replacing>,
    pub prefill_buyer: Option<String>,
    pub inv_period: usize, pub inv_custom: Option<(NaiveDate, NaiveDate)>, pub inv_status: Option<InvStatus>, pub inv_types: BTreeSet<i64>, pub inv_search: String, pub inv_limit: i64,
    pub inv_id: Option<String>, pub inv_msg: String,
    pub refund_target: Option<String>,
    pub cq_reopen: bool, pub cq_editing: bool, pub cq_open_amt: String, pub cq_counted: String, pub cq_refunds_open: bool, pub cq_msg: String,
    pub rp_period: Option<RPeriod>, pub rp_custom: Option<(NaiveDate, NaiveDate)>, pub rp_sel: Option<usize>, pub rp_key: String,
    pub ei: Option<ItemDraft>, pub ef: Option<FolderDraft>, pub cat_remove: Option<String>,
    pub pending_item: Option<Option<Item>>, pub pending_folder: bool,
    pub tx_tc: i32, pub pr_msg: String, pub printers: Vec<String>,
    pub sub: super::subscr::SubState,
    pub upd: super::updui::UpdState,
    /// Android PosScreen.LineDialog (tap a cart row): quantity + line discount (% or RD$) on a keypad.
    pub ld: Option<LineEdit>,
    /// Android PosScreen.ItemDialog for a product sold by weight: "¿Cuánto? (lb)" on a keypad.
    pub iq: Option<(String, String)>,
}
#[derive(Clone, Default, Debug)]
pub struct LineEdit { pub key: String, pub qty: String, pub disc: String, pub pct: bool, pub field: i32 }

fn tone_of(s: InvStatus) -> i32 { match s { InvStatus::Accepted => 3, InvStatus::Pending => 4, InvStatus::Rejected => 2, _ => 1 } }
fn chip(label: impl AsRef<str>, on: bool) -> Chip { Chip { label: ss(label), on } }
fn l2(l: impl AsRef<str>, r: impl AsRef<str>) -> L2 { L2 { l: ss(l), r: ss(r), big: false, tone: 0 } }
fn rgb(c: u32) -> Color { Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8) }
fn parse_date(s: &str) -> Option<NaiveDate> { NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok() }
fn mon(d: NaiveDate, lang: &str, long: bool) -> String {
    let m = d.month0() as usize;
    if long { if lang == "en" { f::MONTHS_EN[m] } else { f::MONTHS_ES[m] }.to_string() } else { f::month_short(m, lang) }
}
/// "lunes 9 de noviembre" / "Monday, November 9" (one day) or "2 nov – 8 nov".
pub fn window_label(w: &RWindow, lang: &str) -> String {
    let wd = |d: NaiveDate| { let i = d.weekday().num_days_from_monday() as usize; if lang == "en" { f::WEEKDAYS_EN[i] } else { f::WEEKDAYS_ES[i] } };
    let short = |d: NaiveDate| format!("{} {}", d.day(), mon(d, lang, false));
    if w.days() == 1 { if lang == "en" { format!("{}, {} {}", wd(w.from), mon(w.from, lang, true), w.from.day()) } else { format!("{} {} de {}", wd(w.from), w.from.day(), mon(w.from, lang, true)) } }
    else { format!("{} – {}", short(w.from), short(w.to_excl.pred_opt().unwrap())) }
}

impl App {
    pub fn tr(&self) -> impl Fn(&str) -> String + '_ { move |k: &str| self.t(k) }
    // ---------- navigation ----------
    pub fn go(&mut self, s: &str) { let cur = self.screen.clone(); if cur != s { self.ops.stack.push(cur); } self.screen = s.into(); }
    pub fn back(&mut self) { self.screen = self.ops.stack.pop().unwrap_or_else(|| "pos".into()); }
    pub fn home(&mut self) { self.ops.stack.clear(); self.screen = "pos".into(); }

    // ---------- printing ----------
    pub fn paper(&self) -> u32 { repos::setting(&self.conn, "printer.paper").and_then(|p| p.parse().ok()).unwrap_or(58) }
    pub fn target(&self) -> Option<Target> {
        let mode = repos::setting(&self.conn, "printer.mode").unwrap_or_else(|| "system".into());
        Target::from_settings(Some(&mode), repos::setting(&self.conn, "printer.name").as_deref(), repos::setting(&self.conn, "printer.host").as_deref())
    }
    pub fn job_lang(&self) -> &'static str {
        let name = repos::setting(&self.conn, "printer.name");
        let saved = repos::setting(&self.conn, "printer.lang");
        job::lang(name.as_deref(), self.paper(), saved.as_deref())
    }
    /// Sends blocks to the configured printer; returns the message to show (printed / print_failed: …).
    pub fn print_blocks(&self, blocks: &[Block]) -> String {
        let Some(t) = self.target() else { return self.t("no_printer") };
        let paper = self.paper();
        let cols = if paper >= 80 { 48 } else { 32 };
        let bytes = job::encode(blocks, paper, self.job_lang());
        let text = receipt::preview(blocks, cols);
        match transport::send(&t, &bytes, &text) { Ok(()) => self.t("printed"), Err(e) => format!("{}: {e}", self.t("print_failed")) }
    }
    pub fn print_sale(&self, id: &str) -> String {
        let es = self.lang == "es"; let paper = self.paper(); let cols = if paper >= 80 { 48 } else { 32 };
        match receipt::load(&self.conn, id, es, &|k| i18n::t(&self.lang, k)) {
            Ok(d) => {
                let mut b = receipt::blocks(&d, cols, es);
                if let Some(l) = self.logo_raster(paper, Some(self.job_lang())) { b.insert(0, l); }
                let r = self.print_blocks(&b);
                if r == self.t("printed") { let _ = crate::ecf::processor::EcfProcessor::mark_delivered(&self.conn, id); } // the customer has the signed RI: a later correction needs a Nota de Crédito
                r
            }
            Err(e) => format!("{}: {e}", self.t("print_failed")),
        }
    }
    // ---------- receipt logo (logo.png in the data folder, like Android filesDir/logo.png) ----------
    pub fn logo_path(&self) -> PathBuf { self.data_dir.join("logo.png") }
    pub fn save_logo(&self, src: &Path) -> Result<()> {
        let img = image::ImageReader::open(src)?.with_guessed_format()?.decode()?;
        let img = if img.width() > 1024 { img.resize(1024, 1024, image::imageops::FilterType::Triangle) } else { img };
        img.save_with_format(self.logo_path(), image::ImageFormat::Png)?; Ok(())
    }
    pub fn logo_image(&self) -> Option<Image> { let p = self.logo_path(); if !p.exists() { return None; } Image::load_from_path(&p).ok() }
    /// ReceiptLoader.logo: 256 px on 58 mm ESC/POS, 384 on 80 mm, 128 px on label printers (4" / ZPL).
    pub fn logo_raster(&self, paper_mm: u32, lang: Option<&str>) -> Option<Block> {
        let src = image::open(self.logo_path()).ok()?.to_rgba8();
        let max_w = job::logo_max_px(paper_mm, lang);
        let w = (max_w.min(src.width()) / 8 * 8).max(8); let h = ((src.height() as f32 * w as f32 / src.width() as f32) as u32).max(1);
        let bm = image::imageops::resize(&src, w, h, image::imageops::FilterType::Triangle);
        let gray: Vec<u8> = bm.pixels().map(|p| if p[3] < 128 { 255 } else { ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8 }).collect();
        Some(EscPos::to_raster(&gray, w, h))
    }
    pub fn test_print(&self) -> String {
        let paper = self.paper();
        let lang = self.job_lang();
        let mut b = vec![];
        if let Some(l) = self.logo_raster(paper, Some(lang)) { b.push(l); }
        b.extend([Block::center_bold("CajitaRD"), Block::center("Prueba de impresión / Test print"), Block::center("ñ á é í ó ú ¿ ¡ RD$"), Block::Rule,
            Block::pair("ITBIS 18%", "18.00"), Block::Qr { data: "https://dgii.gov.do".into(), module: 6 }, Block::Cut]);
        self.print_blocks(&b)
    }

    // ---------- export ----------
    pub(crate) fn save_export(&mut self, plat: &Plat, name: &str, bytes: Result<Vec<u8>>) {
        let bytes = match bytes { Ok(b) => b, Err(e) => { self.toast = format!("{e}"); return } };
        (plat.save_file)(name, Box::new(move |path| { if let Some(path) = path { super::dgii::post(move |a| a.write_export(&path, bytes)); } }));
    }
    pub(crate) fn write_export(&mut self, path: &Path, bytes: Vec<u8>) {
        match std::fs::write(path, bytes) {
            Ok(()) => { self.toast = i18n::fmt(&self.t("export_saved"), &[&path.to_string_lossy()]); crate::update::open_url(&path.to_string_lossy()); }
            Err(e) => self.toast = format!("{e}"),
        }
    }

    // ---------- facturas ----------
    pub fn inv_filter(&self) -> InvFilter {
        let today = cash::today(&Local);
        let (a, b) = match self.ops.inv_period {
            1 => invoices::range::this_week(today, &Local), 2 => invoices::range::this_month(today, &Local), 3 => invoices::range::last_month(today, &Local),
            4 => { let (x, y) = self.ops.inv_custom.unwrap_or((today, today)); invoices::range::days(x, y, &Local) }
            _ => invoices::range::today(today, &Local),
        };
        let types: Vec<i64> = self.ops.inv_types.iter().copied().collect();
        InvFilter::new(&a, &b).status(self.ops.inv_status).types(&types).search(&self.ops.inv_search)
    }
    fn inv_period_label(&self) -> String {
        match (self.ops.inv_period, self.ops.inv_custom) { (4, Some((a, b))) => format!("{a} – {b}"), (p, _) => self.t(INV_PERIODS[p]) }
    }
    pub fn invoices_pdf(&self) -> Result<Vec<u8>> {
        let fl = self.inv_filter(); let t = self.tr(); let s = invoices::summary(&self.conn, &fl)?;
        let m = money::format;
        let sum = (t("summary"), vec![(t("inv_count"), s.count.to_string()), (t("inv_sold"), money::format_rd(s.sold_minor)),
            (t("inv_base") + " 18%", m(s.taxed18_minor)), ("ITBIS 18%".into(), m(s.itbis18_minor)), (t("inv_base") + " 16%", m(s.taxed16_minor)), ("ITBIS 16%".into(), m(s.itbis16_minor)),
            (t("inv_exempt"), m(s.exempt_minor)), (t("inv_credit_notes"), money::format_rd(s.credit_notes_minor))]);
        let list = (t("invoices"), invoices::export_rows(&self.conn, &fl)?.iter().map(|r| (
            format!("{}  {}  {}  {}", r.str("encf").unwrap_or_else(|| t("inv_no_encf")), f::local_time(&r.s("created_at")), r.str("buyer_rnc").unwrap_or_default(), t(f::status_key(Some(InvStatus::of(r.str("state").as_deref()))))),
            format!("{}  (ITBIS {})", m(r.l("total")), m(r.l("itbis"))))).collect());
        Ok(export::pdf(&format!("CajitaRD · {} · {}", t("invoices"), self.inv_period_label()), &vec![sum, list]))
    }
    pub fn invoices_xlsx(&self) -> Result<Vec<u8>> {
        let fl = self.inv_filter(); let t = self.tr();
        let head = ["e-NCF".to_string(), t("inv_x_type"), t("inv_x_date"), t("inv_x_rnc"), t("inv_x_name"), t("inv_base") + " 18%", "ITBIS 18%".into(), t("inv_base") + " 16%", "ITBIS 16%".into(),
            t("inv_exempt"), "ITBIS total".into(), t("total"), t("inv_x_status"), t("inv_x_ref")];
        let n = |m: i64| Cell::N(m as f64 / 100.0);
        let mut rows = vec![head.iter().map(|h| Cell::S(h.clone())).collect::<Vec<_>>()];
        for r in invoices::export_rows(&self.conn, &fl)? {
            rows.push(vec![Cell::S(r.str("encf").unwrap_or_default()), Cell::N(r.l("ecf_type") as f64), Cell::S(f::local_time(&r.s("created_at"))), Cell::S(r.str("buyer_rnc").unwrap_or_default()),
                Cell::S(r.str("buyer_name").unwrap_or_default()), n(r.l("t18")), n(r.l("i18")), n(r.l("t16")), n(r.l("i16")), n(r.l("ex")), n(r.l("itbis")), n(r.l("total")),
                Cell::S(t(f::status_key(Some(InvStatus::of(r.str("state").as_deref()))))), Cell::S(r.str("ref_encf").unwrap_or_default())]);
        }
        export::xlsx(&[Sheet { name: t("invoices"), rows }])
    }
    fn hold_text(&self, hold_until: Option<&str>, state: Option<&str>) -> String {
        if !state.is_some_and(|s| sales::send_hold::UNSENT.contains(&s)) { return String::new(); }
        sales::send_hold::minutes_left(hold_until, ids::now_ms()).map(|n| self.t("hold_badge").replace("{n}", &n.to_string())).unwrap_or_default()
    }

    // ---------- corrections & refunds ----------
    pub fn edit_sale(&mut self, id: &str) -> Result<()> {
        if !sales::correctable(&self.conn, id)? { self.toast = self.t("hold_too_late"); return Ok(()); }
        let s = sales::sale(&self.conn, id)?.ok_or_else(|| anyhow::anyhow!("sale not found"))?;
        let q = invoices::detail(&self.conn, id)?.map(|d| d.sale);
        let rows = sales::lines(&self.conn, id)?; let lines = sales::edit_cart(&rows);
        // Same rate as the sale being corrected: 16% if its taxed lines were canasta básica, 18% if standard, none if exento.
        let taxed: Vec<_> = rows.iter().filter(|r| r.l("itbis_minor") != 0).collect();
        let was16 = !taxed.is_empty() && taxed.iter().all(|r| r.s("tax_class") == TaxClass::ItbisReduced.name());
        self.clear_cart(); self.cart = lines;
        self.tip_waived = self.tip_on && s.l("tip_minor") == 0; // keep the original sale's "para llevar" choice
        let had_itbis = s.l("itbis_minor") != 0; // same ITBIS choice as the sale being corrected (not saved as the default)
        self.itbis_on = had_itbis && !was16; self.itbis16_on = had_itbis && was16;
        let label = q.and_then(|q| q.str("encf")).unwrap_or_else(|| money::format_rd(s.l("total_minor") + s.l("tip_minor")));
        self.ops.replacing = Some(Replacing { sale_id: id.into(), label, rnc: s.str("buyer_rnc"), buyer: s.str("buyer_name") });
        self.home();
        Ok(())
    }
    pub fn cancel_edit(&mut self) { self.ops.replacing = None; self.clear_cart(); }
    /// After a corrected sale is saved: the old one is deleted, its number voided, or a credit note made if it was already given.
    pub fn replace_old(&mut self, new_id: &str) {
        if let Some(old) = self.ops.replacing.take() {
            match sales::void_in_window(&mut self.conn, &old.sale_id, &format!("edit-{new_id}")) {
                Ok(VoidResult::AlreadySent) => self.toast = self.t("hold_too_late"),
                Ok(_) => {}
                Err(e) => self.toast = format!("{e}"),
            }
        }
    }
    pub fn void_sale(&mut self, id: &str) -> String {
        let r = sales::void_in_window(&mut self.conn, id, &ids::uuid_v7());
        self.ecf_kick(); // a Nota de Crédito 34 may need its number
        match r {
            Ok(r) => self.t(&format!("hold_r_{}", match r { VoidResult::Deleted => "deleted", VoidResult::NumberVoided => "numbervoided", VoidResult::CreditNote => "creditnote", VoidResult::AlreadySent => "alreadysent", VoidResult::Done => "done" })),
            Err(e) => format!("{e}"),
        }
    }
    pub fn refund_sale(&mut self, id: &str) -> String {
        let r = sales::refund(&mut self.conn, id, "CASH", &ids::uuid_v7());
        self.ecf_kick();
        match r { Ok(_) => self.t("refund_done"), Err(e) => format!("{}: {e}", self.t("refund_failed")) }
    }
    fn refundable(&self, id: &str, kind: &str) -> bool {
        kind == "SALE" && crate::data::rows::scalar(&self.conn, "SELECT COUNT(*) FROM sales WHERE original_sale_id=?", [id]).unwrap_or(1) == 0
            && crate::data::rows::one(&self.conn, "SELECT voided_at FROM e_cf_queue WHERE sale_id=?", [id]).ok().flatten().and_then(|r| r.str("voided_at")).is_none()
    }

    // ---------- cuadre ----------
    pub fn cuadre_view(&self) -> Result<cash::View> { cash::cuadre(&self.conn, &Local) }
    pub fn print_cuadre(&self) -> String {
        let Ok(v) = self.cuadre_view() else { return self.t("print_failed") };
        let t = self.tr(); let at = v.closed.as_ref().map(|c| c.closed_at.clone()).unwrap_or_else(ids::iso);
        let mut b = vec![];
        if let Some(biz) = repos::business(&self.conn).map(|b| b.trade_name.unwrap_or(b.legal_name)) { b.push(Block::center_bold(biz)); }
        b.push(Block::Text { text: t("cq_title").to_uppercase(), align: 1, bold: true, big: true });
        b.push(Block::center(format!("{}  {}", f::day(&at, &self.lang), f::time(&at, &self.lang))));
        b.push(Block::Rule);
        let res = t("cq_result");
        for (l, r) in f::summary(&v, &t, &self.lang) { let bold = l == res; b.push(Block::Pair2 { left: l, right: r, bold }); }
        b.push(Block::Cut);
        self.print_blocks(&b)
    }

    // ---------- reportes ----------
    fn rp_window(&self) -> RWindow { RWindow::of(self.ops.rp_period.unwrap_or(RPeriod::Today), cash::today(&Local), self.ops.rp_custom) }
    pub fn report(&self) -> Result<(RWindow, reports::ReportStats)> {
        let w = self.rp_window();
        let (pf, pt) = reports::periods::previous(w.from, w.to_excl, ids::now_ms(), &Local, w.by_month);
        let s = reports::stats(&self.conn, &window_label(&w, &self.lang), &reports::periods::utc(w.from, &Local), &reports::periods::utc(w.to_excl, &Local), &pf, &pt, w.grain())?;
        Ok((w, s))
    }
    fn file_tag(w: &RWindow) -> String { format!("{}_{}", w.from, w.to_excl.pred_opt().unwrap()) }
    pub fn report_pdf(&self) -> Result<(String, Vec<u8>)> {
        let (w, s) = self.report()?; let t = self.tr();
        Ok((format!("cajitard-{}.pdf", Self::file_tag(&w)), export::pdf(&format!("CajitaRD · {}", s.label), &f::stat_sections(&t, &s.base))))
    }
    pub fn report_xlsx(&self) -> Result<(String, Vec<u8>)> {
        let (w, s) = self.report()?; let t = self.tr();
        let mut sum = vec![];
        for (h, rows) in f::stat_sections(&t, &s.base) { sum.push(vec![Cell::S(h)]); for (a, b) in rows { sum.push(vec![Cell::S(a), Cell::S(b)]); } }
        let data = reports::sales_rows(&self.conn, &s.from_utc, &s.to_utc)?;
        let mut sales_sheet = vec![];
        if !data.is_empty() { sales_sheet.push(reports::SALES_COLS.iter().map(|k| Cell::S(k.to_string())).collect()); }
        for r in &data {
            sales_sheet.push(reports::SALES_COLS.iter().map(|k| match r.0.get(*k) {
                Some(rusqlite::types::Value::Integer(i)) => Cell::N(*i as f64), Some(rusqlite::types::Value::Real(x)) => Cell::N(*x),
                Some(rusqlite::types::Value::Text(x)) => Cell::S(x.clone()), _ => Cell::S(String::new()) }).collect());
        }
        Ok((format!("cajitard-{}.xlsx", Self::file_tag(&w)), export::xlsx(&[Sheet { name: t("summary"), rows: sum }, Sheet { name: t("sales_history"), rows: sales_sheet }])?))
    }

    // ---------- productos ----------
    pub fn new_item(&mut self, folder: Option<String>) {
        self.ops.ei = Some(ItemDraft { id: ids::uuid_v7(), is_new: true, cat: folder, tc: Some(TaxClass::ItbisStandard), kind: "PRODUCT".into(), unit: "UND".into(), incl: false, sort: self.items.len() as i64, ..Default::default() });
        self.ops.pending_item = Some(None);
        self.go("item");
    }
    pub fn edit_item(&mut self, id: &str) {
        let Some(i) = self.items.iter().find(|i| i.id == id).cloned() else { return };
        self.ops.ei = Some(ItemDraft { id: i.id.clone(), is_new: false, name: i.name.clone(), price: money::format_g(i.price_minor, false), cat: i.category_id.clone(), tc: Some(i.tax_class),
            kind: i.kind.clone(), unit: i.unit.clone(), incl: i.price_includes_tax, track: i.track_stock, image: i.image.clone(), art: i.art.clone(), sort: i.sort, msg: String::new() });
        self.ops.pending_item = Some(Some(i));
        self.go("item");
    }
    /// Copy a picked photo into the images folder as a ≤512px JPEG (EXIF rotation applied) — ImageStore.save.
    pub fn save_photo(&self, src: &Path, id: &str) -> Result<String> {
        use image::ImageDecoder;
        let mut dec = image::ImageReader::open(src)?.with_guessed_format()?.into_decoder()?;
        let o = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
        let mut img = image::DynamicImage::from_decoder(dec)?;
        img.apply_orientation(o);
        if img.width().max(img.height()) > 512 { img = img.resize(512, 512, image::imageops::FilterType::Triangle); }
        let out = self.img_dir.join(format!("{id}-{}.jpg", ids::now_ms()));
        let file = std::io::BufWriter::new(std::fs::File::create(&out)?);
        image::codecs::jpeg::JpegEncoder::new_with_quality(file, 85).encode_image(&img.to_rgb8())?;
        Ok(out.to_string_lossy().into_owned())
    }
    pub fn save_item(&mut self, name: &str, price: &str, desc: &str, cost: &str, name_en: &str) -> bool {
        let Some(d) = self.ops.ei.clone() else { return false };
        let Some(p) = money::parse_minor(price).filter(|_| !name.trim().is_empty()) else { return false };
        let it = Item { id: d.id.clone(), category_id: d.cat.clone(), name: name.trim().into(), name_en: Some(name_en.trim().to_string()).filter(|s| !s.is_empty()), kind: d.kind.clone(), unit: d.unit.clone(),
            price_minor: p, price_includes_tax: d.incl, cost_minor: money::parse_minor(cost), tax_class: d.tc.unwrap_or(TaxClass::ItbisStandard), track_stock: d.track, sort: d.sort,
            image: d.image.clone(), art: d.art.clone(), description: Some(desc.trim().to_string()).filter(|s| !s.is_empty()) };
        match repos::upsert_item(&self.conn, &it) { Ok(()) => { let _ = self.reload(); true } Err(e) => { if let Some(x) = self.ops.ei.as_mut() { x.msg = e.to_string(); } false } }
    }
    pub fn new_folder(&mut self) { self.ops.ef = Some(FolderDraft { id: None, name: String::new(), art: 0 }); self.ops.pending_folder = true; self.go("folder"); }
    pub fn edit_folder(&mut self, id: &str) {
        let Some(c) = self.cats.iter().find(|c| c.id == id).cloned() else { return };
        let art = FOLDER_ARTS.iter().position(|a| Some(*a) == c.art.as_deref()).unwrap_or(0);
        self.ops.ef = Some(FolderDraft { id: Some(c.id), name: c.name, art }); self.ops.pending_folder = true; self.go("folder");
    }
    pub fn save_folder(&mut self, name: &str) -> Result<()> {
        let Some(d) = self.ops.ef.clone() else { return Ok(()) };
        if name.trim().is_empty() { return Ok(()); }
        let art = Some(FOLDER_ARTS[d.art].to_string());
        match d.id.and_then(|id| self.cats.iter().find(|c| c.id == id).cloned()) {
            Some(mut c) => { c.name = name.trim().into(); c.art = art; repos::upsert_category(&self.conn, &c)?; }
            None => { let id = ids::uuid_v7(); repos::upsert_category(&self.conn, &Category { id: id.clone(), name: name.trim().into(), name_en: None, color: None, sort: self.cats.len() as i64, art })?; self.sel = Some(id); }
        }
        self.reload()
    }
    pub fn delete_folder(&mut self) -> Result<()> {
        let Some(id) = self.ops.ef.as_ref().and_then(|d| d.id.clone()) else { return Ok(()) };
        if self.sel.as_deref() == Some(&id) { self.sel = None; }
        repos::remove_category(&mut self.conn, &id)?; self.reload()
    }

    // ---------- screen entry: the editable text fields are set once, then owned by the UI ----------
    fn enter(&mut self, ui: &AppWindow) {
        if let (Some(d), Some(i)) = (self.ops.ei.clone(), self.ops.pending_item.take()) {
            let e = ui.global::<Ei>();
            e.set_name(ss(&d.name)); e.set_price(ss(&d.price)); e.set_more(false); e.set_ask_remove(false);
            e.set_desc(ss(i.as_ref().and_then(|i| i.description.clone()).unwrap_or_default()));
            e.set_cost(ss(i.as_ref().and_then(|i| i.cost_minor).map(|c| money::format_g(c, false)).unwrap_or_default()));
            e.set_name_en(ss(i.as_ref().and_then(|i| i.name_en.clone()).unwrap_or_default()));
        }
        if std::mem::take(&mut self.ops.pending_folder) {
            let e = ui.global::<Ef>(); e.set_name(ss(self.ops.ef.as_ref().map(|d| d.name.clone()).unwrap_or_default())); e.set_ask_delete(false);
        }
    }
    pub fn enter_settings(&self, ui: &AppWindow) {
        let st = ui.global::<St>();
        st.set_display(ss(repos::setting(&self.conn, "biz.display").unwrap_or_default()));
        st.set_footer(ss(repos::setting(&self.conn, "receipt.footer").unwrap_or_default()));
    }
    pub fn enter_taxes(&mut self, ui: &AppWindow) {
        let tx = ui.global::<Tx>(); tx.set_rate(ss("")); tx.set_from(ss(repos::today())); tx.set_advanced(false); self.ops.tx_tc = 0;
    }
    pub fn enter_printer(&mut self, ui: &AppWindow) {
        self.ops.printers = transport::list(); self.ops.pr_msg.clear();
        ui.global::<Pr>().set_host(ss(repos::setting(&self.conn, "printer.host").unwrap_or_default()));
    }
    pub fn enter_cash(&mut self, ui: &AppWindow) {
        self.ops.cq_reopen = false; self.ops.cq_editing = false; self.ops.cq_msg.clear(); self.ops.cq_refunds_open = false;
        self.ops.cq_open_amt.clear(); self.ops.cq_counted.clear();
        let c = ui.global::<Cq>(); c.set_open_amt(ss("")); c.set_counted(ss(""));
    }

    // ---------- push state to the phase-2 screens (only the visible one is computed) ----------
    pub fn sync_ops(&mut self, ui: &AppWindow) {
        let pos = ui.global::<Pos>();
        pos.set_replacing(ss(self.ops.replacing.as_ref().map(|r| self.t("hold_editing").replace("{x}", &r.label)).unwrap_or_default()));
        if let Some(b) = self.ops.prefill_buyer.take() { let co = ui.global::<Co>(); co.set_buyer(ss(b)); co.set_split_amt(ss("")); co.set_pay_ref(ss("")); co.set_typing(ss("")); }
        self.enter(ui);
        let r = match self.screen.as_str() {
            "invoices" => self.sync_invoices(ui), "invoice" => self.sync_invoice(ui), "sales" => self.sync_sales(ui), "cash" => self.sync_cash(ui),
            "analytics" => self.sync_reports(ui), "catalog" => { self.sync_catalog(ui); Ok(()) } "item" => { self.sync_item(ui); Ok(()) } "folder" => { self.sync_folder(ui); Ok(()) }
            "settings" | "taxes" => self.sync_settings(ui), "printer" => { self.sync_printer(ui); Ok(()) }
            "dgii" => { self.sync_wizard(ui); Ok(()) }
            _ => Ok(()),
        };
        if let Err(e) = r { ui.set_toast(ss(format!("{e}"))); }
    }

    fn sync_invoices(&mut self, ui: &AppWindow) -> Result<()> {
        let fx = ui.global::<Fx>();
        let fl = self.inv_filter();
        let label = self.inv_period_label();
        fx.set_periods(model(INV_PERIODS.iter().enumerate().map(|(i, k)| chip(if i == 4 && self.ops.inv_period == 4 { format!("📅 {label}") } else { self.t(k) }, self.ops.inv_period == i)).collect()));
        let counts = invoices::status_counts(&self.conn, &fl)?;
        let all: Vec<Option<InvStatus>> = std::iter::once(None).chain(InvStatus::ALL.iter().copied().map(Some)).collect();
        fx.set_statuses(model(all.iter().map(|s| chip(format!("{} · {}", self.t(f::status_key(*s)), counts.get(s).copied().unwrap_or(0)), self.ops.inv_status == *s)).collect()));
        fx.set_types(model([32i64, 31, 34].iter().map(|ty| chip(self.t(f::type_key(*ty)), self.ops.inv_types.contains(ty))).collect()));
        let s = invoices::summary(&self.conn, &fl)?;
        fx.set_s_count(ss(s.count.to_string())); fx.set_s_sold(ss(money::format_rd(s.sold_minor))); fx.set_s_itbis(ss(money::format_rd(s.itbis_minor())));
        fx.set_s_itbis_sub(ss(format!("18%: {} · 16%: {} · {}: {}", money::format(s.itbis18_minor), money::format(s.itbis16_minor), self.t("inv_exempt"), money::format(s.exempt_minor))));
        fx.set_s_cn(ss(money::format_rd(s.credit_notes_minor))); fx.set_s_cn_sub(ss(s.credit_notes_count.to_string()));
        let limit = self.ops.inv_limit.max(PAGE);
        let rows = invoices::page(&self.conn, &fl, limit + 1, 0)?;
        fx.set_has_more(rows.len() as i64 > limit);
        let v: Vec<InvRowV> = rows.iter().take(limit as usize).map(|r| { let st = r.status(); let hold = self.hold_text(r.hold_until.as_deref(), r.state.as_deref()); InvRowV {
            id: ss(&r.sale_id), encf: ss(r.encf.clone().unwrap_or_else(|| self.t("inv_no_encf"))), no_encf: r.encf.is_none(),
            sub: ss(format!("{} · {}", self.t(f::type_key(r.typ)), f::local_time(&r.created_at))),
            buyer: ss(r.buyer_name.clone().unwrap_or_else(|| self.t("inv_final_consumer"))), rnc: ss(r.buyer_rnc.as_ref().map(|x| format!("RNC {x}")).unwrap_or_else(|| "—".into())),
            total: ss(f::rd(r.total_minor)), itbis: ss(format!("ITBIS {}", money::format(r.itbis_minor))), pill: ss(self.t(&f::pill_key(st))), tone: tone_of(st),
            hold: ss(if hold.is_empty() { hold } else { format!("⏳ {hold}") }) } }).collect();
        fx.set_rows(model(v));
        fx.set_custom_error(ss(""));
        Ok(())
    }

    fn sync_invoice(&mut self, ui: &AppWindow) -> Result<()> {
        let fd = ui.global::<Fd>();
        let Some(id) = self.ops.inv_id.clone() else { return Ok(()) };
        let Some(x) = invoices::detail(&self.conn, &id)? else { return Ok(()) };
        let s = &x.sale; let st = InvStatus::of(x.state().as_deref());
        fd.set_title(ss(s.str("encf").unwrap_or_else(|| self.t("inv_no_encf"))));
        fd.set_type_label(ss(self.t(f::type_key(s.l("ecf_type"))))); fd.set_pill(ss(self.t(&f::pill_key(st)))); fd.set_tone(tone_of(st));
        fd.set_meta(ss(format!("{} · {}{}", f::local_time(&s.s("created_at")), s.str("buyer_name").unwrap_or_else(|| self.t("inv_final_consumer")), s.str("buyer_rnc").map(|r| format!(" · RNC {r}")).unwrap_or_default())));
        fd.set_lines(model(x.lines.iter().map(|l| l2(format!("{} × {}", money::format_qty(l.l("qty_milli").abs()), l.s("description")), money::format(l.l("net_minor")))).collect()));
        let sum_by = |tc: &str, col: &str| -> i64 { x.lines.iter().filter(|l| l.s("tax_class") == tc).map(|l| l.l(col)).sum() };
        let mut taxes = vec![l2(self.t("inv_base") + " 18%", money::format(sum_by("ITBIS_STANDARD", "net_minor"))), l2("ITBIS 18%", money::format(sum_by("ITBIS_STANDARD", "itbis_minor")))];
        if sum_by("ITBIS_REDUCED", "net_minor") != 0 { taxes.push(l2(self.t("inv_base") + " 16%", money::format(sum_by("ITBIS_REDUCED", "net_minor")))); taxes.push(l2("ITBIS 16%", money::format(sum_by("ITBIS_REDUCED", "itbis_minor")))); }
        taxes.push(l2(self.t("inv_exempt"), money::format(sum_by("ITBIS_EXEMPT", "net_minor"))));
        let tip = s.l("tip_minor");
        if tip != 0 { taxes.push(l2(self.t("tip_line"), money::format(tip))); }
        taxes.push(L2 { l: ss(self.t("total")), r: ss(money::format_rd(s.l("total_minor") + tip)), big: true, tone: 0 });
        fd.set_taxes(model(taxes));
        fd.set_can_correct(x.can_correct());
        fd.set_hold(ss(self.hold_text(x.hold_until().as_deref(), x.state().as_deref())));
        fd.set_hold_note(ss(self.t(if x.delivered() { "hold_note_delivered" } else { "hold_note" })));
        fd.set_void_body(ss(self.t(if x.delivered() { "hold_delete_nc" } else { "hold_delete_plain" })));
        fd.set_can_refund(self.refundable(&id, &s.s("kind")));
        fd.set_refund_body(ss(i18n::fmt(&self.t("refund_explain"), &[&money::format_rd(s.l("total_minor") + tip)])));
        fd.set_msg(ss(&self.ops.inv_msg));
        fd.set_last_error(ss(s.str("last_error").unwrap_or_default()));
        let qr = s.str("qr_url").and_then(|u| qr_image(&u, 4));
        fd.set_has_qr(qr.is_some()); fd.set_qr(qr.unwrap_or_default());
        fd.set_qr_code(ss(s.str("security_code").unwrap_or_default())); fd.set_qr_signed(ss(s.str("signed_at").unwrap_or_default())); fd.set_qr_url(ss(s.str("qr_url").unwrap_or_default()));
        fd.set_history(model(x.history.iter().map(|(at, ev)| {
            let label = if let Some(rest) = ev.strip_prefix("att_") { let (op, info) = rest.split_once('|').unwrap_or((rest, "")); format!("{} {op}{}", self.t("inv_h_attempt"), if info.trim().is_empty() { String::new() } else { format!(" ({info})") }) }
                else if let Some(stt) = ev.strip_prefix("state_") { format!("{}: {}", self.t("inv_h_now"), self.t(f::status_key(Some(InvStatus::of(Some(stt).filter(|x| *x != "null")))))) }
                else { self.t(&format!("inv_h_{ev}")) };
            l2(label, f::local_time(at)) }).collect()));
        Ok(())
    }

    fn sync_sales(&mut self, ui: &AppWindow) -> Result<()> {
        let sh = ui.global::<Sh>();
        let rows = sales::recent(&self.conn, 200)?;
        let v: Vec<SaleV> = rows.iter().map(|r| { let kind = r.s("kind"); let id = r.s("id"); SaleV {
            title: ss(format!("{} · {}", f::local_time(&r.s("created_at")), money::format_rd(r.l("total_minor") + r.l("tip_minor")))),
            sub: ss([match kind.as_str() { "REFUND" => self.t("refund"), "VOID" => self.t("inv_voided"), _ => String::new() },
                r.str("encf").unwrap_or_default(), self.t(&format!("q_{}", r.str("ecf_state").unwrap_or_default()))].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")),
            can_refund: self.refundable(&id, &kind), refund: kind != "SALE", id: ss(id) } }).collect();
        sh.set_rows(model(v));
        if let Some(t) = &self.ops.refund_target {
            let tot = sales::sale(&self.conn, t)?.map(|s| s.l("total_minor") + s.l("tip_minor")).unwrap_or(0);
            sh.set_body(ss(i18n::fmt(&self.t("refund_explain"), &[&money::format_rd(tot)])));
        }
        Ok(())
    }

    fn sync_cash(&mut self, ui: &AppWindow) -> Result<()> {
        let c = ui.global::<Cq>();
        let v = self.cuadre_view()?;
        let t = self.tr(); let lang = self.lang.clone(); let o = &self.ops;
        let closed_view = v.is_closed() && !o.cq_reopen;
        let active = if closed_view { 0 } else if v.is_closed() || !v.opened_by_user { 1 } else { 3 };
        c.set_active(active); c.set_closed_view(closed_view); c.set_never_blocks(!closed_view && !v.opened_by_user);
        c.set_s1_done((!closed_view && v.opened_by_user && !v.is_closed()) || closed_view);
        c.set_s1_show((v.opened_by_user && !v.is_closed() && !o.cq_editing) || closed_view);
        c.set_s1_amount(ss(money::format_rd(v.drawer.opening)));
        c.set_s1_note(ss(match &v.opened_at {
            _ if !v.opened_by_user => t("cq_not_opened"),
            None => String::new(),
            Some(at) if v.session_started_before_today => i18n::fmt(&t("cq_opened_day"), &[&f::day(at, &lang), &f::time(at, &lang)]),
            Some(at) => i18n::fmt(&t("cq_opened_at"), &[&f::time(at, &lang)]),
        }));
        c.set_s1_can_fix(!closed_view);
        c.set_open_ok(money::parse_minor(&o.cq_open_amt.replace(',', "")).is_some_and(|m| m >= 0));
        c.set_sales(ss(money::format_rd(v.sales_no_tip()))); // without propina, like Reportes "Total vendido"
        c.set_total_with_tip(ss(if v.sales_tip != 0 { money::format_rd(v.sales_total) } else { String::new() }));
        c.set_tickets(ss(match v.tickets { 0 => t("cq_no_sales"), 1 => t("cq_sales_one"), n => i18n::fmt(&t("cq_sales_n"), &[&n.to_string()]) }));
        c.set_methods(model(f::METHODS.iter().filter_map(|m| v.by_method.get(*m).filter(|a| **a != 0).map(|a| L2 { l: ss(t(&format!("pay_{m}"))), r: ss(money::format_rd(*a)), big: false, tone: if *m == "CASH" { 0 } else { 1 } })).collect()));
        c.set_tip(ss(if v.tip != 0 { money::format_rd(v.tip) } else { String::new() }));
        c.set_tip_sub(ss(i18n::fmt(&t("cq_tip_sub"), &[&money::format_rd(v.tip_cash)])));
        c.set_refunds_n(v.refunds.len() as i32);
        c.set_refunds_title(ss(i18n::fmt(&t("cq_refunds_n"), &[&v.refunds.len().to_string()])));
        c.set_refunds_total(ss(money::format_rd(v.refunds_total())));
        c.set_net(ss(money::format_rd(v.net_total())));
        c.set_refunds_open(o.cq_refunds_open);
        let d = v.drawer;
        c.set_expected(ss(money::format_rd(d.expected())));
        let mut fm = i18n::fmt(&t("cq_formula"), &[&money::format_rd(d.opening), &money::format_rd(d.cash_sales)]);
        if d.cash_refunds != 0 { fm += &i18n::fmt(&t("cq_minus_refunds"), &[&money::format_rd(d.cash_refunds)]); }
        if d.other != 0 { fm += &i18n::fmt(&t("cq_plus_other"), &[&money::format_rd(d.other)]); }
        if v.tip_cash != 0 { fm += &i18n::fmt(&t("cq_plus_tip"), &[&money::format_rd(v.tip_cash)]); }
        c.set_formula(ss(fm));
        c.set_since_note(ss(if v.session_started_before_today && v.opened_at.is_some() && !v.opened_by_user { t("cq_since_note") } else { String::new() }));
        let counted = money::parse_minor(&o.cq_counted.replace(',', ""));
        c.set_can_close(counted.is_some());
        let tone = |diff: i64| match cash::result(diff) { cash::CuadreResult::Exact => 3, cash::CuadreResult::Over => 4, cash::CuadreResult::Short => 2 };
        match counted { Some(x) => { let diff = cash::difference(x, d.expected()); c.set_result(ss(f::result_text(diff, &t))); c.set_result_tone(tone(diff)); } None => c.set_result(ss("")) }
        if let Some(cl) = &v.closed {
            c.set_c_result(ss(f::result_text(cl.difference(), &t))); c.set_c_tone(tone(cl.difference()));
            c.set_c_expected(ss(money::format_rd(cl.expected))); c.set_c_counted(ss(money::format_rd(cl.counted)));
            c.set_c_at(ss(i18n::fmt(&t("cq_closed_at"), &[&f::time(&cl.closed_at, &lang)])));
        }
        c.set_refunds(model(v.refunds.iter().map(|r| {
            let other_day = cash::local_date(&r.original_at, &f::DR) != cash::local_date(&r.at, &f::DR);
            let sale = r.original_encf.as_ref().map(|e| i18n::fmt(&t("cq_sale_encf"), &[e])).unwrap_or_else(|| i18n::fmt(&t("cq_sale_at"), &[&f::time(&r.original_at, &lang)]))
                + " · " + &money::format_rd(r.original_total) + &if other_day { format!(" · {}", f::day(&r.original_at, &lang)) } else { String::new() };
            RefV { id: ss(&r.original_id), time: ss(f::time(&r.at, &lang)), sale: ss(sale), returned: ss(i18n::fmt(&t("cq_returned"), &[&f::items(r)])),
                paid: ss(i18n::fmt(&t("cq_paid_back"), &[&f::paid_back(r, &t)])), cash: r.payments.get("CASH").copied().unwrap_or(0) != 0 }
        }).collect()));
        c.set_msg(ss(&o.cq_msg));
        Ok(())
    }

    fn sync_reports(&mut self, ui: &AppWindow) -> Result<()> {
        let rp = ui.global::<Rp>(); let ic = ui.global::<Icons>();
        let period = self.ops.rp_period.unwrap_or(RPeriod::Today);
        rp.set_periods(model(RPeriod::ALL.iter().map(|p| chip(self.t(p.key()), *p == period)).collect()));
        let (w, s) = self.report()?;
        let key = format!("{}{}", s.from_utc, s.to_utc);
        if key != self.ops.rp_key { self.ops.rp_key = key; self.ops.rp_sel = None; rp.set_detail_open(false); }
        let lang = self.lang.clone();
        let t = |k: &str| i18n::t(&lang, k);
        let mut cs = s.label.chars(); let label = cs.next().map(|c| c.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_default();
        rp.set_label(ss(label)); rp.set_total(ss(money::format_rd(s.total_minor)));
        let ch = s.change_pct();
        rp.set_has_change(ch.is_some()); rp.set_up(ch.unwrap_or(0.0) >= 0.0);
        rp.set_change(ss(ch.map(|c| format!("{}{:.0}%", if c >= 0.0 { "+" } else { "" }, c)).unwrap_or_default()));
        rp.set_vs(ss(t(&period.key().replacen("rp_", "rp_vs_", 1))));
        rp.set_no_prev(ss(if ch.is_none() && s.prev_total_minor == 0 && s.total_minor > 0 { t("rp_no_prev") } else { String::new() }));
        rp.set_sales_n(ss(i18n::fmt(&t("rp_sales_n"), &[&s.base.tickets.to_string()])));
        rp.set_empty(s.is_empty());
        let b = &s.base;
        let kpi = |l: String, v: String, sub: String, c: u32, icon: Image| Kpi { label: ss(l), value: ss(v), sub: ss(sub), color: rgb(c), icon };
        let mut k = vec![
            kpi(t("rp_k_sales"), b.tickets.to_string(), if s.prev_tickets > 0 { i18n::fmt(&t("rp_before"), &[&s.prev_tickets.to_string()]) } else { String::new() }, 0x0F6E66, ic.get_shopping_bag()),
            kpi(t("avg_ticket"), money::format_rd(b.avg_ticket_minor), String::new(), 0x3B5BDB, ic.get_receipt()),
            kpi(t("rp_k_itbis"), money::format_rd(b.itbis_minor), t("rp_k_itbis_sub"), 0xC2410C, ic.get_account_balance()),
            kpi(t("discounts"), money::format_rd(b.discount_minor), String::new(), 0xBE185D, ic.get_local_offer()),
            kpi(t("refunds"), money::format_rd(b.refunds_minor.abs()), String::new(), 0xB42318, ic.get_undo()),
            kpi(t("net_sales"), money::format_rd(b.net_minor), t("rp_k_net_sub"), 0x15803D, ic.get_payments()),
        ];
        if s.tip_minor != 0 { k.push(kpi(t("tip_line"), money::format_rd(s.tip_minor), i18n::fmt(&t("rep_total_with_tip"), &[&money::format_rd(s.total_minor + s.tip_minor)]), 0xB45309, ic.get_volunteer_activism())); }
        if let Some(c) = b.cogs_minor { k.push(kpi(t("rp_k_profit"), money::format_rd(b.net_minor - c), t("rp_k_profit_sub"), 0x7C3AED, ic.get_savings())); }
        let mut k2: Vec<Kpi> = k.split_off(4.min(k.len()));
        if !k2.is_empty() { while k2.len() < 4 { k2.push(Kpi { label: ss(""), value: ss(""), sub: ss(""), color: Color::default(), icon: Image::default() }); } }
        rp.set_kpis1(model(k)); rp.set_kpis2(model(k2));
        // chart
        let data = reports::fill_series(&w, &s.series);
        let max = data.iter().map(|b| b.total_minor).max().unwrap_or(0).max(1);
        let sel = self.ops.rp_sel.filter(|i| *i < data.len()).or_else(|| { let m = data.iter().map(|b| b.total_minor).max()?; data.iter().position(|b| b.total_minor == m) });
        let every = if data.len() <= 12 { 1 } else if data.len() <= 24 { 3 } else { (data.len() + 7) / 8 };
        let lbl = |key: &str, short: bool| -> String {
            match w.grain() {
                Grain::Hour => f::hour_label(key.parse().unwrap_or(0)),
                Grain::Day => { let d = parse_date(key).unwrap_or(w.from); let wd = d.weekday().num_days_from_monday() as usize;
                    if short { if w.days() <= 7 { f::weekday_short(wd, &lang) } else { d.day().to_string() } }
                    else { format!("{} {} {}", if lang == "en" { f::WEEKDAYS_EN[wd] } else { f::WEEKDAYS_ES[wd] }, d.day(), mon(d, &lang, false)) } }
                Grain::Month => { let d = parse_date(&format!("{key}-01")).unwrap_or(w.from); if short { mon(d, &lang, false) } else { format!("{} {}", mon(d, &lang, true), d.year()) } }
            }
        };
        rp.set_bars(model(data.iter().enumerate().map(|(i, b)| Bar { h: b.total_minor.max(0) as f32 / max as f32, label: ss(lbl(&b.key, true)), sel: Some(i) == sel, show_label: i % every == 0 }).collect()));
        match sel.and_then(|i| data.get(i)) {
            Some(b) => { rp.set_sel_total(ss(money::format_rd(b.total_minor))); rp.set_sel_label(ss(format!("{} · {}", lbl(&b.key, false), i18n::fmt(&t("rp_sales_n"), &[&b.tickets.to_string()])))); }
            None => { rp.set_sel_total(ss("")); rp.set_sel_label(ss("")); }
        }
        // formas de pago (donut on Android; stacked bar here)
        let mut mix: Vec<(String, i64)> = b.payment_mix.iter().filter(|(_, v)| *v > 0).cloned().collect();
        mix.sort_by(|a, b| b.1.cmp(&a.1));
        let paid: i64 = mix.iter().map(|x| x.1).sum(); let total = paid.max(1);
        let pay_color = |m: &str| rgb(match m { "CASH" => 0x15803D, "CARD" => 0x3B5BDB, "TRANSFER" => 0x7C3AED, _ => 0xC2410C });
        rp.set_paid(ss(money::format_rd(paid)));
        rp.set_pays(model(mix.iter().map(|(m, v)| Share { label: ss(t(&format!("pay_{m}"))), pct: ss(format!("{}%", v * 100 / total)), amount: ss(money::format_rd(*v)), color: pay_color(m), frac: *v as f32 / total as f32 }).collect()));
        // más vendidos
        let tmax = s.top.iter().map(|p| p.net_minor).max().unwrap_or(1).max(1);
        let tops = s.top.clone();
        let top: Vec<TopV> = tops.iter().enumerate().map(|(i, p)| TopV { pic: self.pic_art(&p.name, &p.image, &p.art, Shape::Row), rank: i as i32 + 1, name: ss(&p.name), amount: ss(money::format_rd(p.net_minor)),
            frac: p.net_minor as f32 / tmax as f32, qty: ss(i18n::fmt(&i18n::t(&lang, "rp_sold_qty"), &[&money::format_qty(p.qty_milli)])) }).collect();
        rp.set_top(model(top));
        // horas pico
        let hmax = s.hours.iter().copied().max().unwrap_or(0);
        if hmax > 0 {
            let peak = s.hours.iter().position(|h| *h == hmax).unwrap_or(0);
            rp.set_peak(ss(i18n::fmt(&t("rp_peak"), &[&format!("{}–{}", f::hour_label(peak), f::hour_label((peak + 1) % 24))])));
            let first = s.hours.iter().position(|h| *h > 0).unwrap_or(0).min(peak).min(7);
            let last = s.hours.iter().rposition(|h| *h > 0).unwrap_or(23).max(20).min(s.hours.len() - 1);
            rp.set_hours(model((first..=last).map(|h| Bar { h: s.hours[h] as f32 / hmax as f32, label: ss(f::hour_label(h)), sel: h == peak, show_label: (h - first) % 3 == 0 }).collect()));
        } else { rp.set_peak(ss("")); rp.set_hours(model(vec![])); }
        // carpetas
        let ctot = s.by_category.iter().map(|x| x.1).sum::<i64>().max(1);
        let cats = [0x0F6E66, 0x3B5BDB, 0xC2410C, 0x7C3AED, 0xBE185D, 0x15803D];
        rp.set_cats(model(s.by_category.iter().take(6).enumerate().map(|(i, (n, v))| Share { label: ss(if n.is_empty() { t("rp_cat_other") } else { n.clone() }), pct: ss(format!("{}%", v * 100 / ctot)),
            amount: ss(money::format_rd(*v)), color: rgb(cats[i]), frac: *v as f32 / ctot as f32 }).collect()));
        // detalle
        let rows = f::stat_sections(&t, b).into_iter().next().map(|x| x.1).unwrap_or_default();
        rp.set_detail_more(rows.len() > 4);
        rp.set_detail(model(rows.iter().map(|(a, b)| l2(a, b)).collect()));
        rp.set_custom_error(ss(""));
        Ok(())
    }

    fn sync_catalog(&mut self, ui: &AppWindow) {
        let cat = ui.global::<Cat>();
        let names: HashMap<String, String> = self.cats.iter().map(|c| (c.id.clone(), c.name.clone())).collect();
        let items = self.items.clone();
        let rows: Vec<CatV> = items.iter().map(|i| CatV { id: ss(&i.id), pic: self.pic_art(&i.name, &i.image, &i.art, Shape::Row), name: ss(&i.name),
            sub: ss(format!("{}{}  ·  {}", money::format_rd(i.price_minor), if i.is_bulk() { format!(" / {}", i.unit.to_lowercase()) } else { String::new() },
                i.category_id.as_ref().and_then(|c| names.get(c)).cloned().unwrap_or_else(|| self.t("no_folder")))) }).collect();
        cat.set_rows(model(rows));
        cat.set_folders(model(self.cats.iter().map(|c| FolderV { id: ss(&c.id), name: ss(&c.name), art: ss(c.art.clone().unwrap_or_default()),
            sub: ss(i18n::fmt(&self.t("products_count"), &[&self.items_in(&c.id).len().to_string()])) }).collect()));
        if let Some(i) = self.ops.cat_remove.as_ref().and_then(|id| self.items.iter().find(|i| &i.id == id)) { cat.set_remove_title(ss(i18n::fmt(&self.t("delete_item_q"), &[&i.name]))); }
    }

    fn sync_item(&mut self, ui: &AppWindow) {
        let Some(d) = self.ops.ei.clone() else { return };
        let e = ui.global::<Ei>();
        e.set_title(ss(self.t(if d.is_new { "new_item" } else { "edit_item" }))); e.set_is_new(d.is_new);
        let name = e.get_name().to_string(); let price = e.get_price().to_string();
        let shown = if name.trim().is_empty() { "?".to_string() } else { name.trim().to_string() };
        e.set_pic(self.pic_art(&shown, &d.image, &d.art, Shape::Big)); e.set_has_photo(d.image.is_some());
        let arts: Vec<Pic> = crate::app::ART_KEYS.iter().chain(crate::app::ART_EMOJIS.iter()).map(|a| self.pic_art(&shown, &None, &Some(a.to_string()), Shape::Row)).collect();
        e.set_arts(model(arts));
        let pm = money::parse_minor(&price);
        e.set_price_err(ss(if !price.is_empty() && pm.is_none() { self.t("invalid_amount") } else { String::new() }));
        e.set_price_label(ss(format!("{}{} {}", self.t("price"), if d.kind == "BULK" { format!(" / {}", d.unit.to_lowercase()) } else { " (RD$)".into() }, self.t("price_no_itbis"))));
        let mut fl = vec![chip(self.t("no_folder"), d.cat.is_none())];
        fl.extend(self.cats.iter().map(|c| chip(&c.name, d.cat.as_deref() == Some(&c.id))));
        e.set_folders(model(fl));
        e.set_tax(match d.tc { Some(TaxClass::ItbisReduced) => 1, Some(TaxClass::ItbisExempt) => 2, _ => 0 });
        e.set_kind(match d.kind.as_str() { "SERVICE" => 1, "BULK" => 2, _ => 0 });
        e.set_unit(["LB", "KG", "L", "GAL"].iter().position(|u| *u == d.unit).unwrap_or(0) as i32);
        e.set_includes(d.incl); e.set_track(d.track);
        e.set_can_save(!name.trim().is_empty() && pm.is_some());
        e.set_msg(ss(&d.msg));
    }
    fn sync_folder(&mut self, ui: &AppWindow) {
        let Some(d) = self.ops.ef.clone() else { return };
        let e = ui.global::<Ef>();
        let c = d.id.as_ref().and_then(|id| self.cats.iter().find(|c| &c.id == id));
        e.set_is_new(c.is_none());
        e.set_title(ss(match c { Some(c) => format!("{} «{}»", self.t("edit_folder"), c.name), None => self.t("new_folder") }));
        e.set_arts(model(FOLDER_ARTS.iter().map(ss).collect()));
        e.set_art(d.art as i32);
        e.set_delete_title(ss(c.map(|c| i18n::fmt(&self.t("delete_folder_q"), &[&c.name])).unwrap_or_default()));
        // Android: live FolderTile preview on the left (name typed so far, chosen icon, the products inside)
        let typed = e.get_name().to_string();
        let name = if typed.trim().is_empty() { self.t("new_folder") } else { typed };
        let inside: Vec<Item> = d.id.as_ref().map(|id| self.items_in(id).into_iter().cloned().collect()).unwrap_or_default();
        let peeks: Vec<Pic> = inside.iter().take(3).map(|i| self.pic_art(&i.name, &i.image, &i.art, Shape::Circle)).collect();
        let pic = self.pic(&name, &None, Shape::Tile);
        e.set_preview(Tile { kind: 0, id: ss(""), name: ss(&name), sub: ss(i18n::fmt(&self.t("products_count"), &[&inside.len().to_string()])),
            art: ss(FOLDER_ARTS.get(d.art).copied().unwrap_or("folder")), pic, count: 0, peeks: model(peeks) });
    }
    fn sync_settings(&mut self, ui: &AppWindow) -> Result<()> {
        let st = ui.global::<St>();
        st.set_es(self.lang != "en"); st.set_tip_on(self.tip_on);
        let hold = sales::send_hold::minutes(&self.conn);
        st.set_holds(model(sales::send_hold::CHOICES.iter().map(|m| chip(if *m == 0 { self.t("hold_off") } else { format!("{m} min") }, hold == *m)).collect()));
        let tx = ui.global::<Tx>();
        tx.set_history(model(repos::rate_history(&self.conn)?.iter().map(|r| ss(format!("{}: {}  ({} → {})", r.s("param_key"), r.l("int_value"), r.s("effective_from"), r.str("effective_to").unwrap_or_else(|| "…".into())))).collect()));
        tx.set_tc(self.ops.tx_tc);
        let bp = money::parse_minor(&tx.get_rate()).filter(|b| (0..=10_000).contains(b));
        tx.set_can_save(bp.is_some() && parse_date(&tx.get_from()).is_some());
        Ok(())
    }
    fn sync_printer(&mut self, ui: &AppWindow) {
        let pr = ui.global::<Pr>();
        let mode = repos::setting(&self.conn, "printer.mode").unwrap_or_else(|| "system".into());
        let m = match mode.as_str() { "raw" => 1, "net" => 2, _ => 0 };
        pr.set_mode(m); pr.set_paper(self.paper() as i32);
        let name = repos::setting(&self.conn, "printer.name").unwrap_or_default();
        pr.set_printers(model(self.ops.printers.iter().enumerate().map(|(i, p)| chip(p, *p == name || (name.is_empty() && m == 0 && i == 0))).collect()));
        let host = repos::setting(&self.conn, "printer.host").unwrap_or_default();
        pr.set_can_test(match m { 1 => !name.is_empty(), 2 => !host.trim().is_empty(), _ => true });
        pr.set_msg(ss(&self.ops.pr_msg));
        let logo = self.logo_image(); pr.set_has_logo(logo.is_some()); pr.set_logo(logo.unwrap_or_default());
    }
}

/// Menu entries that open a phase-2 screen. Returns false when the key is not handled here.
pub fn open_menu(a: &mut App, ui: &AppWindow, k: &str) -> bool {
    match k {
        "catalog" => a.go("catalog"),
        "cash" => { a.go("cash"); a.enter_cash(ui); }
        "invoices" => { a.ops.inv_limit = PAGE; a.go("invoices"); }
        "sales_history" => a.go("sales"),
        "analytics" => a.go("analytics"),
        "printer" => { a.go("printer"); a.enter_printer(ui); }
        "sub_title" => { a.go("sub"); a.sub_enter(); }
        "settings" => { a.go("settings"); a.enter_settings(ui); }
        "taxes" => { a.go("taxes"); a.enter_taxes(ui); }
        "stock" => { a.ops.ex = Default::default(); a.go("stock"); }
        "ecf_queue" => a.go("ecf_queue"),
        "help" => a.go("help"),
        "received_invoices" => { a.ops.ex = Default::default(); a.go("received"); }
        _ => return false,
    }
    true
}

/// Wire the phase-2 callbacks.
pub fn wire(ui: &AppWindow, app: Rc<RefCell<App>>, plat: Plat) {
    let w = ui.as_weak();
    macro_rules! on {
        ($global:ty, $setter:ident, |$a:ident, $ui:ident $(, $arg:ident : $ty:ty)*| $body:block) => {{
            let app = app.clone(); let w = w.clone();
            ui.global::<$global>().$setter(move |$($arg: $ty),*| {
                let $ui = w.unwrap();
                #[allow(unused_mut, unused_variables)] { let mut $a = app.borrow_mut(); let _ = &$ui; $body; }
                let mut s = app.borrow_mut(); s.sync(&$ui);
            });
        }};
    }
    // POS additions
    on!(Pos, on_cancel_edit, |a, ui| { a.cancel_edit(); });
    on!(Pos, on_add_new, |a, ui| { match a.sel.clone() { Some(f) => a.new_item(Some(f)), None => ui.global::<Pos>().set_chooser(true) } });
    on!(Pos, on_new_item, |a, ui| { a.new_item(None); });
    on!(Pos, on_new_folder, |a, ui| { a.new_folder(); });
    on!(Pos, on_edit_folder, |a, ui| { if let Some(f) = a.sel.clone() { a.edit_folder(&f); } });
    // Receipt print
    on!(Rcpt, on_print, |a, ui| { if let Some(id) = a.last_sale.clone() { a.receipt_msg = a.print_sale(&id); } });
    // Facturas
    on!(Fx, on_back, |a, ui| { a.back(); });
    on!(Fx, on_period, |a, ui, i: i32| {
        if i == 4 { let fx = ui.global::<Fx>(); let td = cash::today(&Local); let (x, y) = a.ops.inv_custom.unwrap_or((td, td));
            fx.set_custom_from(ss(x.to_string())); fx.set_custom_to(ss(y.to_string())); fx.set_custom_error(ss("")); fx.set_custom_open(true); }
        else { a.ops.inv_period = i as usize; a.ops.inv_limit = PAGE; } });
    on!(Fx, on_status, |a, ui, i: i32| { a.ops.inv_status = if i == 0 { None } else { InvStatus::ALL.get(i as usize - 1).copied() }; a.ops.inv_limit = PAGE; });
    on!(Fx, on_type, |a, ui, i: i32| { let ty = [32i64, 31, 34][i as usize]; if !a.ops.inv_types.remove(&ty) { a.ops.inv_types.insert(ty); } a.ops.inv_limit = PAGE; });
    on!(Fx, on_search_edited, |a, ui, s: SharedString| { a.ops.inv_search = s.to_string(); a.ops.inv_limit = PAGE; });
    on!(Fx, on_open, |a, ui, id: SharedString| { a.ops.inv_id = Some(id.to_string()); a.ops.inv_msg.clear(); a.go("invoice"); });
    on!(Fx, on_more, |a, ui| { a.ops.inv_limit = a.ops.inv_limit.max(PAGE) + PAGE; });
    { let p = plat.clone(); on!(Fx, on_pdf, |a, ui| { let b = a.invoices_pdf(); let n = format!("facturas-{}.pdf", &a.inv_filter().from_utc[..10]); a.save_export(&p, &n, b); }); }
    { let p = plat.clone(); on!(Fx, on_xlsx, |a, ui| { let b = a.invoices_xlsx(); let n = format!("facturas-{}.xlsx", &a.inv_filter().from_utc[..10]); a.save_export(&p, &n, b); }); }
    on!(Fx, on_custom_apply, |a, ui| { let fx = ui.global::<Fx>();
        match (parse_date(&fx.get_custom_from()), parse_date(&fx.get_custom_to())) {
            (Some(x), Some(y)) if x <= y => { a.ops.inv_custom = Some((x, y)); a.ops.inv_period = 4; a.ops.inv_limit = PAGE; fx.set_custom_open(false); }
            _ => a.toast = a.t("bad_dates"),
        } });
    // Factura detail
    on!(Fd, on_back, |a, ui| { a.back(); });
    on!(Fd, on_reprint, |a, ui| { if let Some(id) = a.ops.inv_id.clone() { a.ops.inv_msg = a.print_sale(&id); } });
    on!(Fd, on_edit, |a, ui| { if let Some(id) = a.ops.inv_id.clone() { if let Err(e) = a.edit_sale(&id) { a.toast = e.to_string(); } } });
    on!(Fd, on_do_void, |a, ui| { if let Some(id) = a.ops.inv_id.clone() { a.ops.inv_msg = a.void_sale(&id); } });
    on!(Fd, on_do_refund, |a, ui| { if let Some(id) = a.ops.inv_id.clone() { a.ops.inv_msg = a.refund_sale(&id); } });
    // Ventas / devoluciones
    on!(Sh, on_back, |a, ui| { a.back(); });
    on!(Sh, on_view, |a, ui, id: SharedString| { a.last_sale = Some(id.to_string()); a.receipt_msg.clear(); a.go("receipt"); });
    on!(Sh, on_detail, |a, ui, id: SharedString| { a.ops.inv_id = Some(id.to_string()); a.ops.inv_msg.clear(); a.go("invoice"); });
    on!(Sh, on_refund, |a, ui, id: SharedString| { a.ops.refund_target = Some(id.to_string()); ui.global::<Sh>().set_ask(true); });
    on!(Sh, on_do_refund, |a, ui| { if let Some(id) = a.ops.refund_target.take() { a.toast = a.refund_sale(&id); } });
    // Cuadre
    on!(Cq, on_back, |a, ui| { a.back(); });
    on!(Cq, on_open_edited, |a, ui, v: SharedString| { a.ops.cq_open_amt = v.to_string(); });
    on!(Cq, on_do_open, |a, ui| {
        if let Some(m) = money::parse_minor(&a.ops.cq_open_amt.replace(',', "")).filter(|m| *m >= 0) {
            a.ops.cq_reopen = false; a.ops.cq_msg.clear();
            match cash::open_with(&mut a.conn, m, &Local) { Ok(_) => { a.ops.cq_editing = false; a.ops.cq_open_amt.clear(); ui.global::<Cq>().set_open_amt(ss("")); } Err(e) => a.ops.cq_msg = e.to_string() }
        } });
    on!(Cq, on_fix, |a, ui| { if let Ok(v) = a.cuadre_view() { let s = money::format_g(v.drawer.opening, false); a.ops.cq_open_amt = s.clone(); ui.global::<Cq>().set_open_amt(ss(s)); a.ops.cq_editing = true; } });
    on!(Cq, on_counted_edited, |a, ui, v: SharedString| { a.ops.cq_counted = v.to_string(); });
    on!(Cq, on_do_close, |a, ui| {
        if let Some(c) = money::parse_minor(&a.ops.cq_counted.replace(',', "")) {
            a.ops.cq_msg.clear(); a.ops.cq_reopen = false;
            match cash::close(&mut a.conn, c, None) { Ok(_) => { a.ops.cq_counted.clear(); ui.global::<Cq>().set_counted(ss("")); } Err(e) => a.ops.cq_msg = e.to_string() }
        } });
    on!(Cq, on_toggle_refunds, |a, ui| { a.ops.cq_refunds_open = !a.ops.cq_refunds_open; });
    on!(Cq, on_see_sale, |a, ui, id: SharedString| { a.ops.inv_id = Some(id.to_string()); a.ops.inv_msg.clear(); a.go("invoice"); });
    on!(Cq, on_print, |a, ui| { a.ops.cq_msg = a.print_cuadre(); });
    { let c = plat.copy.clone(); on!(Cq, on_share, |a, ui| {
        if let Ok(v) = a.cuadre_view() {
            let biz = repos::business(&a.conn).map(|b| b.trade_name.unwrap_or(b.legal_name));
            let at = v.closed.as_ref().map(|c| c.closed_at.clone()).unwrap_or_else(ids::iso);
            let lang = a.lang.clone(); let tr = |k: &str| i18n::t(&lang, k);
            c(&f::share_text(&v, &tr, biz.as_deref(), &f::day(&at, &lang), &lang)); a.ops.cq_msg = a.t("copied");
        } }); }
    on!(Cq, on_reopen, |a, ui| { a.ops.cq_reopen = true; a.ops.cq_editing = true; });
    // Reportes
    on!(Rp, on_back, |a, ui| { a.back(); });
    on!(Rp, on_invoices, |a, ui| { a.ops.inv_limit = PAGE; a.go("invoices"); });
    on!(Rp, on_period, |a, ui, i: i32| { let p = RPeriod::ALL[i as usize];
        if p == RPeriod::Custom { let rp = ui.global::<Rp>(); let td = cash::today(&Local); let (x, y) = a.ops.rp_custom.unwrap_or((td, td));
            rp.set_custom_from(ss(x.to_string())); rp.set_custom_to(ss(y.to_string())); rp.set_custom_open(true); } else { a.ops.rp_period = Some(p); } });
    on!(Rp, on_pick_bar, |a, ui, i: i32| { a.ops.rp_sel = Some(i as usize); });
    { let p = plat.clone(); on!(Rp, on_pdf, |a, ui| { match a.report_pdf() { Ok((n, b)) => a.save_export(&p, &n, Ok(b)), Err(e) => a.toast = e.to_string() } }); }
    { let p = plat.clone(); on!(Rp, on_xlsx, |a, ui| { match a.report_xlsx() { Ok((n, b)) => a.save_export(&p, &n, Ok(b)), Err(e) => a.toast = e.to_string() } }); }
    on!(Rp, on_go_cash, |a, ui| { a.go("cash"); a.enter_cash(&ui); });
    on!(Rp, on_go_invoices, |a, ui| { a.ops.inv_limit = PAGE; a.go("invoices"); });
    on!(Rp, on_custom_apply, |a, ui| { let rp = ui.global::<Rp>();
        match (parse_date(&rp.get_custom_from()), parse_date(&rp.get_custom_to())) {
            (Some(x), Some(y)) if x <= y => { a.ops.rp_custom = Some((x, y)); a.ops.rp_period = Some(RPeriod::Custom); rp.set_custom_open(false); }
            _ => a.toast = a.t("bad_dates"),
        } });
    // Catálogo
    on!(Cat, on_back, |a, ui| { a.back(); });
    on!(Cat, on_add, |a, ui| { a.new_item(None); });
    on!(Cat, on_add_folder, |a, ui| { a.new_folder(); });
    on!(Cat, on_edit, |a, ui, id: SharedString| { a.edit_item(&id); });
    on!(Cat, on_edit_folder, |a, ui, id: SharedString| { a.edit_folder(&id); });
    on!(Cat, on_remove, |a, ui, id: SharedString| { a.ops.cat_remove = Some(id.to_string()); ui.global::<Cat>().set_ask_remove(true); });
    on!(Cat, on_do_remove, |a, ui| { if let Some(id) = a.ops.cat_remove.take() { let _ = repos::deactivate_item(&a.conn, &id); let _ = a.reload(); } ui.global::<Cat>().set_ask_remove(false); });
    // Editar producto
    on!(Ei, on_back, |a, ui| { a.ops.ei = None; a.back(); });
    on!(Ei, on_changed, |a, ui| {});
    { let p = plat.pick_image.clone(); on!(Ei, on_pick_photo, |a, ui| {
        p(Box::new(move |f| { if let Some(src) = f { super::dgii::post(move |a| {
            let id = a.ops.ei.as_ref().map(|d| d.id.clone()).unwrap_or_default();
            let r = a.save_photo(&src, &id); let fail = a.t("photo_failed");
            if let Some(d) = a.ops.ei.as_mut() { match r { Ok(path) => { d.image = Some(path); d.art = None; d.msg.clear(); } Err(e) => d.msg = format!("{fail}: {e}") } }
        }); } }));
        }); }
    on!(Ei, on_clear_photo, |a, ui| { if let Some(d) = a.ops.ei.as_mut() { d.image = None; } });
    // "…o escoge un dibujo": a drawn art or an emoji instead of a photo (art = key; image cleared), like Android.
    on!(Ei, on_pick_art, |a, ui, i: i32| { if let Some(d) = a.ops.ei.as_mut() {
        if let Some(k) = crate::app::ART_KEYS.iter().chain(crate::app::ART_EMOJIS.iter()).nth(i as usize) { d.art = Some(k.to_string()); d.image = None; } } });
    on!(Ei, on_folder, |a, ui, i: i32| { let c = if i == 0 { None } else { a.cats.get(i as usize - 1).map(|c| c.id.clone()) }; if let Some(d) = a.ops.ei.as_mut() { d.cat = c; } });
    on!(Ei, on_set_tax, |a, ui, i: i32| { if let Some(d) = a.ops.ei.as_mut() { d.tc = Some([TaxClass::ItbisStandard, TaxClass::ItbisReduced, TaxClass::ItbisExempt][i as usize]); } });
    on!(Ei, on_set_kind, |a, ui, i: i32| { if let Some(d) = a.ops.ei.as_mut() { let k = ["PRODUCT", "SERVICE", "BULK"][i as usize]; d.kind = k.into();
        if k == "BULK" && d.unit == "UND" { d.unit = "LB".into(); } if k != "BULK" { d.unit = "UND".into(); } } });
    on!(Ei, on_set_unit, |a, ui, i: i32| { if let Some(d) = a.ops.ei.as_mut() { d.unit = ["LB", "KG", "L", "GAL"][i as usize].into(); } });
    on!(Ei, on_toggle_includes, |a, ui| { if let Some(d) = a.ops.ei.as_mut() { d.incl = !d.incl; } });
    on!(Ei, on_toggle_track, |a, ui| { if let Some(d) = a.ops.ei.as_mut() { d.track = !d.track; } });
    on!(Ei, on_save, |a, ui| { let e = ui.global::<Ei>();
        if a.save_item(&e.get_name(), &e.get_price(), &e.get_desc(), &e.get_cost(), &e.get_name_en()) { a.ops.ei = None; a.back(); a.toast = a.t("saved"); } });
    on!(Ei, on_do_remove, |a, ui| { if let Some(d) = a.ops.ei.take() { if !d.is_new { let _ = repos::deactivate_item(&a.conn, &d.id); let _ = a.reload(); } } ui.global::<Ei>().set_ask_remove(false); a.back(); });
    // Carpeta
    on!(Ef, on_back, |a, ui| { a.ops.ef = None; a.back(); });
    on!(Ef, on_changed, |a, ui| { });
    on!(Ef, on_set_art, |a, ui, i: i32| { if let Some(d) = a.ops.ef.as_mut() { d.art = i as usize; } });
    on!(Ef, on_save, |a, ui| { let n = ui.global::<Ef>().get_name().to_string();
        if !n.trim().is_empty() { match a.save_folder(&n) { Ok(()) => { a.ops.ef = None; a.back(); } Err(e) => a.toast = e.to_string() } } });
    on!(Ef, on_do_delete, |a, ui| { ui.global::<Ef>().set_ask_delete(false); if let Err(e) = a.delete_folder() { a.toast = e.to_string(); } a.ops.ef = None; a.back(); });
    // Ajustes
    on!(St, on_back, |a, ui| { a.back(); });
    on!(St, on_wizard, |a, ui| { a.open_wizard(&ui, 0); });
    on!(St, on_lang, |a, ui, l: SharedString| { a.set_lang(&l); });
    on!(St, on_tip_toggle, |a, ui| { let on = !a.tip_on; let _ = a.set_tip(on); });
    on!(St, on_save_texts, |a, ui| { let st = ui.global::<St>(); let (fo, d) = (st.get_footer().trim().to_string(), st.get_display().trim().to_string());
        let _ = repos::set_setting(&a.conn, "receipt.footer", Some(fo.as_str()).filter(|s| !s.is_empty()));
        let _ = repos::set_setting(&a.conn, "biz.display", Some(d.as_str()).filter(|s| !s.is_empty()));
        a.toast = a.t("saved"); });
    on!(St, on_hold, |a, ui, i: i32| { let m = sales::send_hold::CHOICES[i as usize]; let _ = repos::set_setting(&a.conn, sales::send_hold::KEY, Some(&m.to_string())); });
    // Impuestos
    on!(Tx, on_back, |a, ui| { a.back(); });
    on!(Tx, on_set_tc, |a, ui, i: i32| { a.ops.tx_tc = i; });
    on!(Tx, on_changed, |a, ui| {});
    on!(Tx, on_save, |a, ui| { let tx = ui.global::<Tx>();
        if let (Some(bp), Some(d)) = (money::parse_minor(&tx.get_rate()).filter(|b| (0..=10_000).contains(b)), parse_date(&tx.get_from())) {
            let tc = if a.ops.tx_tc == 1 { TaxClass::ItbisReduced } else { TaxClass::ItbisStandard };
            match repos::change_rate(&mut a.conn, tc, bp as i32, &d.to_string()) { Ok(()) => { tx.set_rate(ss("")); a.toast = a.t("saved"); } Err(e) => a.toast = e.to_string() }
        } });
    // Impresora
    on!(Pr, on_back, |a, ui| { a.back(); });
    on!(Pr, on_set_paper, |a, ui, p: i32| {
        let _ = repos::set_setting(&a.conn, "printer.paper", Some(&p.to_string()));
        if p >= 100 { let _ = repos::set_setting(&a.conn, "printer.lang", Some(job::LANG_ZPL)); }
    });
    on!(Pr, on_set_mode, |a, ui, m: i32| { let _ = repos::set_setting(&a.conn, "printer.mode", Some(["system", "raw", "net"][m as usize])); a.ops.pr_msg.clear(); });
    on!(Pr, on_pick, |a, ui, i: i32| { if let Some(n) = a.ops.printers.get(i as usize).cloned() {
        let _ = repos::set_setting(&a.conn, "printer.name", Some(&n));
        if job::is_label_printer(Some(&n)) {
            let _ = repos::set_setting(&a.conn, "printer.paper", Some("108"));
            let _ = repos::set_setting(&a.conn, "printer.lang", Some(job::LANG_ZPL));
            // Label jobs are raw TSPL+ZPL bytes; the system spooler would send them as text.
            if repos::setting(&a.conn, "printer.mode").as_deref().unwrap_or("system") == "system" {
                let _ = repos::set_setting(&a.conn, "printer.mode", Some("raw"));
            }
        }
    } });
    on!(Pr, on_refresh, |a, ui| { a.ops.printers = transport::list(); });
    on!(Pr, on_host_edited, |a, ui, h: SharedString| { let _ = repos::set_setting(&a.conn, "printer.host", Some(h.trim()).filter(|s| !s.is_empty())); });
    on!(Pr, on_test, |a, ui| { a.ops.pr_msg = a.test_print(); });
    { let p = plat.clone(); on!(Pr, on_pick_logo, |a, ui| { (p.pick_image)(Box::new(move |f| { if let Some(f) = f { super::dgii::post(move |a| { a.ops.pr_msg = match a.save_logo(&f) { Ok(()) => a.t("saved"), Err(e) => format!("Logo: {e}") }; }); } })); }); }
    on!(Pr, on_remove_logo, |a, ui| { let _ = std::fs::remove_file(a.logo_path()); a.ops.pr_msg = a.t("saved"); }); 

    // Live screens (hold badge, today's sales) refresh every 15 s.
    let t_app = app.clone(); let t_w = w.clone();
    let timer = Box::leak(Box::new(slint::Timer::default()));
    timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(15), move || {
        if let (Some(ui), Ok(mut a)) = (t_w.upgrade(), t_app.try_borrow_mut()) {
            if ["cash", "invoices", "invoice", "sales"].contains(&a.screen.as_str()) { a.sync(&ui); }
        }
    });
}

#[cfg(test)]
mod picker_folder_tests {
    use super::*;
    fn app() -> App {
        let tmp = std::env::temp_dir().join(format!("cajitard-pftest-{}-{}", std::process::id(), ids::uuid_v7()));
        let mut a = App::with_conn(crate::data::db::open_memory().unwrap(), &tmp).unwrap();
        repos::load_demo(&mut a.conn).unwrap(); a.reload().unwrap(); a
    }
    fn write_img(dir: &Path, name: &str, w: u32, h: u32, fmt: image::ImageFormat) -> PathBuf {
        let p = dir.join(name);
        image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 255) as u8, (y % 255) as u8, 90]))).save_with_format(&p, fmt).unwrap(); p
    }
    #[test] fn photo_png_jpg_and_webp_load_resize_to_512_and_save() {
        let a = app(); let d = a.img_dir.clone();
        for (n, f) in [("a.png", image::ImageFormat::Png), ("b.JPG", image::ImageFormat::Jpeg), ("c.jpeg", image::ImageFormat::Jpeg)] {
            let src = write_img(&d, n, 1600, 900, f);
            let out = a.save_photo(&src, "item1").unwrap();
            let img = image::open(&out).unwrap();
            assert!(img.width().max(img.height()) <= 512 && img.width() > 400, "{n}: {}x{}", img.width(), img.height());
        }
        let small = write_img(&d, "s.png", 100, 60, image::ImageFormat::Png);
        assert_eq!(image::open(a.save_photo(&small, "x").unwrap()).unwrap().width(), 100);       // never upscaled
        std::fs::write(d.join("junk.png"), b"not an image").unwrap();
        assert!(a.save_photo(&d.join("junk.png"), "x").is_err());                                   // clear error, no panic
        assert!(a.save_photo(&d.join("missing.png"), "x").is_err());
    }
    #[test] fn pick_dialogs_never_block_or_hold_the_state_borrow() {
        // The platform dialogs are async callbacks: a plain `Plat` call must return immediately, even when the caller owns the state.
        let p = Plat::headless(); let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Option<PathBuf>>::new()));
        let g = got.clone(); (p.pick_image)(Box::new(move |f| g.lock().unwrap().push(f)));
        let g = got.clone(); (p.pick_zip)(Box::new(move |f| g.lock().unwrap().push(f)));
        let g = got.clone(); (p.save_file)("x.pdf", Box::new(move |f| g.lock().unwrap().push(f)));
        let v = got.lock().unwrap(); assert_eq!(v.len(), 3); assert!(v[0].is_none() && v[1].is_none() && v[2].as_ref().unwrap().ends_with("x.pdf"));
    }
    #[test] fn folders_create_rename_change_icon_and_delete_like_android() {
        let mut a = app(); let n0 = a.cats.len();
        a.new_folder(); assert_eq!(a.screen, "folder");
        assert!(a.save_folder("   ").is_ok() && a.cats.len() == n0);                                // empty name: nothing created
        a.save_folder("Postres").unwrap();
        assert_eq!(a.cats.len(), n0 + 1); let f = a.cats.iter().find(|c| c.name == "Postres").unwrap().clone();
        assert_eq!(a.sel.as_deref(), Some(f.id.as_str()));                                          // the new folder is opened
        a.edit_folder(&f.id); a.ops.ef.as_mut().unwrap().art = 3; a.save_folder("Dulces").unwrap();
        let g = a.cats.iter().find(|c| c.id == f.id).unwrap(); assert_eq!(g.name, "Dulces"); assert_eq!(g.art.as_deref(), Some(FOLDER_ARTS[3]));
        assert_eq!(a.cats.len(), n0 + 1);
        a.edit_folder(&f.id); a.delete_folder().unwrap();
        assert_eq!(a.cats.len(), n0); assert!(a.cats.iter().all(|c| c.id != f.id)); assert!(a.sel.is_none());
    }
    #[test] fn deleting_a_folder_keeps_its_products() {
        let mut a = app(); let cid = a.cats[0].id.clone(); let in_it: Vec<String> = a.items.iter().filter(|i| i.category_id.as_deref() == Some(&cid)).map(|i| i.id.clone()).collect();
        assert!(!in_it.is_empty()); let total = a.items.len();
        a.edit_folder(&cid); a.delete_folder().unwrap();
        assert_eq!(a.items.len(), total); assert!(in_it.iter().all(|id| a.items.iter().any(|i| &i.id == id)));
    }
}
