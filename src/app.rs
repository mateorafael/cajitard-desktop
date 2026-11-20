//! App state + wiring between the Slint UI and the ported core/data layers (the desktop twin of `ui/Vm.kt`).
use crate::core::cart::{self, CartLine, CartTotals, Discount, TaxClass, TIP_BP};
use crate::core::{ids, money};
use crate::data::{catalog_import, db, repos};
use crate::data::repos::{Category, Item, PaymentIn};
use crate::i18n;
use crate::print::receipt;
use crate::ui::*;
use anyhow::Result;
use rusqlite::Connection;
use slint::{Color, ComponentHandle, Image, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub mod dgii;
pub mod extras;
pub mod more;
pub mod ops;
pub mod subscr;
pub mod updui;
pub use ops::{Pick, Plat};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Default, Clone)]
pub struct CheckoutState {
    pub method: String,
    pub given: Option<i64>,
    pub quick_sel: i32,
    pub typing: String,
    pub payments: Vec<PaymentIn>,
    pub rnc: String,
    pub buyer: String,
    pub pay_ref: String,
    /// "Dividir pago": how much is paid with the selected method (any method).
    pub split_amt: String,
}

pub struct App {
    pub conn: Connection,
    pub data_dir: PathBuf,
    pub img_dir: PathBuf,
    pub lang: String,
    pub screen: String,
    pub cats: Vec<Category>,
    pub items: Vec<Item>,
    pub sel: Option<String>,
    pub cart: Vec<CartLine>,
    pub global: Option<Discount>,
    pub tip_on: bool,
    pub tip_waived: bool,
    /// "ITBIS 18%" toggle at the end of the sale (setting "itbis.enabled"; on unless turned off). Prices are always without ITBIS.
    pub itbis_on: bool,
    /// "16% ITBIS (canasta básica)" toggle (setting "itbis16.enabled"). Never on together with 18%. Both off = exento.
    pub itbis16_on: bool,
    /// The saved choice for new sales. While correcting a sale ("Editar") the switches follow that sale and are not saved.
    pub itbis_saved: bool,
    pub itbis16_saved: bool,
    pub checkout_key: String,
    pub co: CheckoutState,
    pub last_sale: Option<String>,
    pub receipt_msg: String,
    pub toast: String,
    pub oa_amt: String,
    pub update: Option<crate::update::Entry>,
    pub ops: ops::Ops,
    pub certs: crate::ecf::cert::CertStore,
    pub wz: dgii::Wiz,
    pub bg: dgii::Bg,
    images: HashMap<String, Image>,
}

/// Java `String.hashCode` (UTF-16 code units), so folder/product colors match the Android app exactly.
pub fn java_hash(s: &str) -> i32 { s.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32)) }
const PALETTE: [(u32, u32); 6] = [(0x14918A, 0x0B524C), (0x5B7CFA, 0x3046B8), (0xF59E0B, 0xC2570C), (0xA78BFA, 0x6D28D9), (0xF472B6, 0xBE185D), (0x34D399, 0x047857)];
pub fn tint(seed: &str) -> (Color, Color) {
    let (a, b) = PALETTE[java_hash(seed).rem_euclid(6) as usize];
    (Color::from_rgb_u8((a >> 16) as u8, (a >> 8) as u8, a as u8), Color::from_rgb_u8((b >> 16) as u8, (b >> 8) as u8, b as u8))
}
/// Amount of one part of a split payment, or None if it isn't a valid part (must be > 0 and leave something to pay with another method).
pub fn split_part(method: &str, typed: Option<i64>, cash_given: Option<i64>, remaining: i64) -> Option<i64> {
    let amt = typed.unwrap_or_else(|| if method == "CASH" { cash_given.unwrap_or(0).min(remaining) } else { 0 });
    (amt >= 1 && amt < remaining).then_some(amt)
}
/// Android `keyInput`: digits with at most `decimals` decimals, 12 characters at most.
pub fn key_input(cur: &str, k: &str, decimals: usize) -> String {
    match k {
        "<" => { let mut s = cur.to_string(); s.pop(); s }
        "." => if decimals == 0 || cur.contains('.') { cur.into() } else if cur.is_empty() { "0.".into() } else { format!("{cur}.") },
        d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
            if let Some(p) = cur.find('.') { if cur.len() - p - 1 >= decimals { return cur.into(); } }
            if cur == "0" { d.into() } else if cur.len() >= 12 { cur.into() } else { format!("{cur}{d}") }
        }
        _ => cur.into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape { Tile, Circle, Row, Big }

/// Cover-crop to the target box and paint transparent corners (anti-aliased). Sizes are 2x the logical size.
pub fn thumb(path: &Path, shape: Shape) -> Option<Image> {
    let src = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    Some(thumb_of(&src, shape))
}
/// Drawn product arts of the Android app (Art.kt drawArt, rendered by the app itself and bundled): square + tile-shaped versions.
pub const ART_KEYS: [&str; 6] = ["coffee", "soda", "bread", "empanada", "banana", "rice"];
/// The emoji pictures offered by the Android app (Art.emojis), drawn over the name's gradient.
pub const ART_EMOJIS: [&str; 12] = ["🍗", "🥤", "🍺", "🧃", "🥚", "🧀", "🍅", "🥑", "🍫", "🧴", "🧼", "💊"];
fn art_bytes(key: &str, tile: bool) -> Option<&'static [u8]> {
    macro_rules! a { ($k:literal) => { (include_bytes!(concat!("../ui/art/", $k, ".jpg")) as &[u8], include_bytes!(concat!("../ui/art/", $k, "_tile.jpg")) as &[u8]) } }
    let (sq, tl) = match key { "coffee" => a!("coffee"), "soda" => a!("soda"), "bread" => a!("bread"), "empanada" => a!("empanada"), "banana" => a!("banana"), "rice" => a!("rice"), _ => return None };
    Some(if tile { tl } else { sq })
}
fn emoji_bytes(e: &str) -> Option<&'static [u8]> {
    const E: [&[u8]; 12] = [include_bytes!("../ui/art/emoji0.png"), include_bytes!("../ui/art/emoji1.png"), include_bytes!("../ui/art/emoji2.png"), include_bytes!("../ui/art/emoji3.png"),
        include_bytes!("../ui/art/emoji4.png"), include_bytes!("../ui/art/emoji5.png"), include_bytes!("../ui/art/emoji6.png"), include_bytes!("../ui/art/emoji7.png"),
        include_bytes!("../ui/art/emoji8.png"), include_bytes!("../ui/art/emoji9.png"), include_bytes!("../ui/art/emoji10.png"), include_bytes!("../ui/art/emoji11.png")];
    ART_EMOJIS.iter().position(|x| *x == e).map(|i| E[i])
}
pub fn art_image(art: &str, shape: Shape) -> Option<Image> {
    let b = art_bytes(art, matches!(shape, Shape::Tile))?;
    Some(thumb_of(&image::load_from_memory(b).ok()?, shape))
}
pub fn emoji_image(art: &str) -> Option<Image> {
    let img = image::load_from_memory(emoji_bytes(art)?).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some(Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(img.as_raw(), w, h)))
}
pub fn thumb_of(src: &image::DynamicImage, shape: Shape) -> Image {
    let (w, h, r_top, r_bottom) = match shape { Shape::Tile => (400u32, 339u32, 48.0f32, 0.0f32), Shape::Circle => (104, 104, 52.0, 52.0), Shape::Row => (128, 128, 32.0, 32.0), Shape::Big => (600, 600, 56.0, 56.0) };
    let mut img = src.resize_to_fill(w, h, image::imageops::FilterType::Triangle).to_rgba8();
    let cover = |x: f32, y: f32, r: f32, cx: f32, cy: f32| -> f32 { if r <= 0.0 { return 1.0; } let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt(); (r - d + 0.5).clamp(0.0, 1.0) };
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let (wf, hf) = (w as f32, h as f32);
        let a = if fy < r_top && fx < r_top { cover(fx, fy, r_top, r_top, r_top) }
            else if fy < r_top && fx > wf - r_top { cover(fx, fy, r_top, wf - r_top, r_top) }
            else if fy > hf - r_bottom && fx < r_bottom { cover(fx, fy, r_bottom, r_bottom, hf - r_bottom) }
            else if fy > hf - r_bottom && fx > wf - r_bottom { cover(fx, fy, r_bottom, wf - r_bottom, hf - r_bottom) }
            else { 1.0 };
        if a < 1.0 { p.0[3] = (p.0[3] as f32 * a) as u8; }
    }
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(img.as_raw(), w, h);
    Image::from_rgba8(buf)
}

/// The DGII verification QR as a crisp black-on-white image (4-module quiet zone, `scale` px per module).
pub fn qr_image(data: &str, scale: u32) -> Option<Image> {
    let code = qrcode::QrCode::with_error_correction_level(data.as_bytes(), qrcode::EcLevel::M).ok()?;
    let n = code.width() as u32; let colors = code.to_colors(); let q = 4u32; let side = (n + 2 * q) * scale;
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side, side);
    let px = buf.make_mut_slice();
    for y in 0..side { for x in 0..side {
        let (mx, my) = ((x / scale) as i64 - q as i64, (y / scale) as i64 - q as i64);
        let dark = mx >= 0 && my >= 0 && (mx as u32) < n && (my as u32) < n && colors[(my as u32 * n + mx as u32) as usize] == qrcode::Color::Dark;
        let v = if dark { 0 } else { 255 };
        px[(y * side + x) as usize] = slint::Rgba8Pixel { r: v, g: v, b: v, a: 255 };
    } }
    Some(Image::from_rgba8(buf))
}

fn ss(s: impl AsRef<str>) -> SharedString { SharedString::from(s.as_ref()) }
fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> { ModelRc::new(VecModel::from(v)) }

impl App {
    pub fn open(data_dir: &Path) -> Result<App> {
        std::fs::create_dir_all(data_dir)?;
        let path = data_dir.join("cajitard.db");
        let conn = db::open(&path)?;
        let mut a = Self::with_conn(conn, data_dir)?;
        a.bg.db_path = Some(path);
        Ok(a)
    }
    pub fn with_conn(conn: Connection, data_dir: &Path) -> Result<App> {
        let img_dir = data_dir.join("images");
        std::fs::create_dir_all(&img_dir)?;
        let lang = repos::setting(&conn, "app.lang").unwrap_or_else(|| "es".into());
        let tip_on = repos::setting(&conn, "tip.enabled").as_deref() == Some("1");
        let itbis16_on = repos::setting(&conn, "itbis16.enabled").as_deref() == Some("1");
        let itbis_on = !itbis16_on && repos::setting(&conn, "itbis.enabled").as_deref() != Some("0");
        let _ = repos::cash_current_or_open(&conn); // automatic, invisible cash session (fondo 0) — same as Android
        let mut a = App { conn, data_dir: data_dir.into(), img_dir, lang, screen: "pos".into(), cats: vec![], items: vec![], sel: None, cart: vec![], global: None,
            tip_on, tip_waived: false, itbis_on, itbis16_on, itbis_saved: itbis_on, itbis16_saved: itbis16_on, checkout_key: ids::uuid_v7(), co: CheckoutState { method: "CASH".into(), quick_sel: -1, ..Default::default() },
            last_sale: None, receipt_msg: String::new(), toast: String::new(), oa_amt: String::new(), update: None, ops: ops::Ops::default(),
            certs: dgii::certs(), wz: dgii::Wiz::default(), bg: dgii::Bg::default(), images: HashMap::new() };
        // "Modo demostración" is gone (Android 0.9.22): an old DEMO setting falls back to the real setup, without touching any data.
        let has_cert = a.certs.has(); let _ = crate::ecf::processor::demo_off(&a.conn, has_cert);
        a.reload()?;
        Ok(a)
    }
    pub fn t(&self, k: &str) -> String { i18n::t(&self.lang, k) }
    pub fn reload(&mut self) -> Result<()> {
        self.cats = repos::categories(&self.conn)?;
        self.items = repos::items(&self.conn)?;
        if let Some(s) = &self.sel { if !self.cats.iter().any(|c| &c.id == s) { self.sel = None; } }
        Ok(())
    }
    pub fn set_tip(&mut self, on: bool) -> Result<()> { self.tip_on = on; self.tip_waived = false; repos::set_setting(&self.conn, "tip.enabled", Some(if on { "1" } else { "0" })) }
    pub fn set_itbis(&mut self, on: bool) { self.itbis_on = on; if on { self.itbis16_on = false; } self.save_itbis(); }
    pub fn set_itbis16(&mut self, on: bool) { self.itbis16_on = on; if on { self.itbis_on = false; } self.save_itbis(); }
    fn save_itbis(&mut self) {
        if self.ops.replacing.is_some() { return; } // correcting a sale: follow that sale, don't change the default
        self.itbis_saved = self.itbis_on; self.itbis16_saved = self.itbis16_on;
        let _ = repos::set_setting(&self.conn, "itbis.enabled", Some(if self.itbis_on { "1" } else { "0" }));
        let _ = repos::set_setting(&self.conn, "itbis16.enabled", Some(if self.itbis16_on { "1" } else { "0" }));
    }
    pub fn set_lang(&mut self, l: &str) { self.lang = l.into(); let _ = repos::set_setting(&self.conn, "app.lang", Some(l)); }

    // ---------- catalog ----------
    fn name_of_cat(&self, c: &Category) -> String { if self.lang == "en" { c.name_en.clone().unwrap_or(c.name.clone()) } else { c.name.clone() } }
    fn name_of(&self, i: &Item) -> String { if self.lang == "en" { i.name_en.clone().unwrap_or(i.name.clone()) } else { i.name.clone() } }
    pub fn loose_items(&self) -> Vec<&Item> { self.items.iter().filter(|i| i.category_id.as_ref().is_none_or(|c| !self.cats.iter().any(|k| &k.id == c))).collect() }
    pub fn items_in(&self, folder: &str) -> Vec<&Item> { self.items.iter().filter(|i| i.category_id.as_deref() == Some(folder)).collect() }
    pub fn import_zip(&mut self, path: &Path) -> Result<catalog_import::ImportResult> {
        let r = catalog_import::import_zip_path(path, &mut self.conn, &self.img_dir)?;
        self.images.clear();
        self.reload()?;
        Ok(r)
    }

    // ---------- cart (same rules as Vm.kt) ----------
    pub fn tip_bp(&self) -> i32 { if self.tip_on && !self.tip_waived { TIP_BP } else { 0 } }
    /// The cart as it will be charged: the sale-level switches decide the tax of every line (CartMath.withToggles).
    pub fn sale_lines(&self) -> Vec<CartLine> {
        let today = repos::today();
        let r18 = Some(repos::rate_bp(&self.conn, TaxClass::ItbisStandard, &today)).filter(|r| *r > 0).unwrap_or(1800);
        let r16 = Some(repos::rate_bp(&self.conn, TaxClass::ItbisReduced, &today)).filter(|r| *r > 0).unwrap_or(1600);
        cart::with_toggles(&self.cart, self.itbis_on, r18, self.itbis16_on, r16)
    }
    pub fn totals(&self) -> CartTotals { cart::totals(&self.sale_lines(), self.global, self.tip_bp()) }
    pub fn add_item(&mut self, id: &str, qty_milli: i64) {
        let Some(i) = self.items.iter().find(|i| i.id == id).cloned() else { return };
        let bp = repos::rate_bp(&self.conn, i.tax_class, &repos::today());
        if let Some(l) = self.cart.iter_mut().find(|l| l.item_id.as_deref() == Some(&i.id) && l.options.is_empty() && l.discount.is_none() && !i.is_bulk()) {
            l.qty_milli += qty_milli; return;
        }
        let mut l = CartLine::new(&ids::uuid_v7(), &i.name, qty_milli, i.price_minor, i.tax_class, bp).inclusive(i.price_includes_tax);
        l.item_id = Some(i.id.clone()); l.unit = i.unit.clone(); l.unit_cost_minor = i.cost_minor; l.is_service = i.is_service();
        self.cart.push(l);
    }
    pub fn add_open_amount(&mut self, amount: i64, desc: &str, tc: TaxClass) {
        let bp = repos::rate_bp(&self.conn, tc, &repos::today());
        let mut l = CartLine::new(&ids::uuid_v7(), desc, 1000, amount, tc, bp); // typed amount is without ITBIS, like every price: the switch adds 18% on top
        l.is_open_amount = true;
        self.cart.push(l);
    }
    pub fn set_qty(&mut self, key: &str, q: i64) {
        if q <= 0 { self.cart.retain(|l| l.key != key) } else if let Some(l) = self.cart.iter_mut().find(|l| l.key == key) { l.qty_milli = q }
    }
    pub fn count_of(&self, item_id: &str) -> i64 {
        self.cart.iter().filter(|l| l.item_id.as_deref() == Some(item_id)).map(|l| if l.unit == "UND" { l.qty_milli / 1000 } else { 1 }).sum()
    }
    /// LineDialog OK: the typed quantity, then the line discount (empty = no discount), exactly like Vm.setQty + setLineDiscount.
    pub fn apply_line_edit(&mut self, d: &ops::LineEdit) {
        if let Some(q) = money::parse_qty_milli(&d.qty) { self.set_qty(&d.key, q); }
        let v = money::parse_minor(&d.disc).filter(|v| *v > 0);
        let disc = v.map(|v| if d.pct { Discount::Percent(v.min(10_000) as i32) } else { Discount::Amount(v) });
        if let Some(l) = self.cart.iter_mut().find(|l| l.key == d.key) { l.discount = disc; }
    }
    pub fn clear_cart(&mut self) {
        self.cart.clear(); self.global = None; self.tip_waived = false; self.checkout_key = ids::uuid_v7();
        if self.ops.replacing.is_none() { self.itbis_on = self.itbis_saved; self.itbis16_on = self.itbis16_saved; }
    }

    // ---------- checkout (CheckoutScreen.kt) ----------
    pub fn start_checkout(&mut self) {
        // Suscripción: ONLY new sales are ever blocked (red screen). Everything else in the app keeps working.
        if self.sub_gate().blocked { self.go("subblock"); return; }
        let keep = (self.co.rnc.clone(), self.co.buyer.clone());
        self.co = CheckoutState { method: "CASH".into(), quick_sel: -1, ..Default::default() };
        let _ = keep;
        // "Editar": the corrected sale keeps the buyer of the one it replaces
        let (rnc, buyer) = self.ops.replacing.as_ref().map(|r| (r.rnc.clone().unwrap_or_default(), r.buyer.clone().unwrap_or_default())).unwrap_or_default();
        self.co.rnc = rnc; self.co.buyer = buyer.clone(); self.ops.prefill_buyer = Some(buyer);
        self.screen = "checkout".into();
    }
    fn paid(&self) -> i64 { self.co.payments.iter().map(|p| p.amount_minor).sum() }
    pub fn remaining(&self) -> i64 { self.totals().total_minor() - self.paid() }
    fn cash_given(&self) -> Option<i64> { if !self.co.typing.is_empty() { money::parse_minor(&self.co.typing) } else { self.co.given } }
    fn change(&self) -> i64 { match (self.co.method.as_str(), self.cash_given()) { ("CASH", Some(g)) => g - self.remaining(), _ => 0 } }
    fn cash_short(&self) -> bool { self.co.method == "CASH" && self.cash_given().is_some_and(|g| g < self.remaining()) }
    fn rnc_ok(&self) -> bool { let r = &self.co.rnc; r.is_empty() || (r.chars().all(|c| c.is_ascii_digit()) && (r.len() == 9 || r.len() == 11)) }
    pub fn quick(&mut self, i: i32) {
        let v = match i { 0 => self.remaining(), 1 => 50_000, 2 => 100_000, _ => 200_000 };
        self.co.given = Some(v); self.co.quick_sel = i; self.co.typing.clear();
    }
    fn current_payment(&self) -> PaymentIn {
        let rem = self.remaining();
        if self.co.method == "CASH" { let mut p = PaymentIn::new("CASH", rem); p.tendered_minor = Some(self.cash_given().unwrap_or(rem).max(rem)); p }
        else { let mut p = PaymentIn::new(&self.co.method, rem); p.reference = Some(self.co.pay_ref.trim().to_string()).filter(|s| !s.is_empty()); p }
    }
    /// Works from any method: card / transfer / crédito first, or cash first (the cash given is used if no amount is typed).
    pub fn split(&mut self) {
        let rem = self.remaining();
        if let Some(amt) = split_part(&self.co.method, money::parse_minor(&self.co.split_amt), self.cash_given(), rem) {
            let mut p = PaymentIn::new(&self.co.method, amt);
            if self.co.method == "CASH" { p.tendered_minor = Some(amt) } else { p.reference = Some(self.co.pay_ref.trim().to_string()).filter(|s| !s.is_empty()) }
            self.co.payments.push(p); self.co.split_amt.clear(); self.co.typing.clear(); self.co.given = None; self.co.quick_sel = -1; self.co.pay_ref.clear();
        }
    }
    pub fn apply_discount(&mut self, txt: &str, pct: bool) {
        let v = money::parse_minor(txt).filter(|v| *v > 0);
        self.global = v.map(|v| if pct { Discount::Percent(v.min(10_000) as i32) } else { Discount::Amount(v) });
        self.co.payments.clear(); self.co.given = None; self.co.typing.clear(); self.co.quick_sel = -1;
    }
    pub fn can_finish(&self) -> bool { !self.cart.is_empty() && self.rnc_ok() && (self.remaining() == 0 || !self.cash_short()) }
    pub fn finish(&mut self) -> Result<String> {
        if self.sub_gate().blocked { self.go("subblock"); anyhow::bail!(self.t("sub_blocked_title")); }
        let tot = self.totals();
        let mut all = self.co.payments.clone();
        if self.remaining() > 0 { all.push(self.current_payment()); }
        let rnc = Some(self.co.rnc.trim()).filter(|s| !s.is_empty());
        let buyer = Some(self.co.buyer.trim()).filter(|s| !s.is_empty());
        let key = self.checkout_key.clone();
        let req = repos::CheckoutRequest { idempotency_key: &key, totals: &tot, payments: &all, buyer_rnc: rnc, buyer_name: buyer, note: None };
        // The corrected sale replaces the old one in ONE transaction; if the old one reached the DGII while editing, nothing is charged.
        let id = match self.ops.replacing.clone() {
            None => repos::checkout(&mut self.conn, &req)?,
            Some(old) => match repos::checkout_replacing(&mut self.conn, &req, &old.sale_id)? {
                Some(id) => { self.ops.replacing = None; id }
                None => { self.ops.replacing = None; self.clear_cart(); self.toast = self.t("hold_too_late"); self.home(); anyhow::bail!(self.t("hold_too_late")); }
            },
        };
        self.ecf_kick();
        self.clear_cart();
        self.last_sale = Some(id.clone());
        self.receipt_msg.clear();
        self.ops.stack = vec!["pos".into()];
        self.screen = "receipt".into();
        Ok(id)
    }
    pub fn receipt_text(&self) -> (String, Option<receipt::ReceiptData>) {
        let Some(id) = &self.last_sale else { return (String::new(), None) };
        let es = self.lang == "es";
        let cols = if repos::setting(&self.conn, "printer.paper").and_then(|p| p.parse::<u32>().ok()).unwrap_or(58) >= 80 { 48 } else { 32 };
        match receipt::load(&self.conn, id, es, &|k| i18n::t(&self.lang, k)) {
            Ok(d) => (receipt::preview(&receipt::blocks(&d, cols, es), cols), Some(d)),
            Err(e) => (format!("{e}"), None),
        }
    }

    // ---------- images ----------
    /// Photos are pre-cropped and pre-masked here (rounded corners / circles), so they look the same with every renderer
    /// and big camera photos never reach the GPU.
    fn image(&mut self, path: &Option<String>, shape: Shape) -> Option<Image> {
        let p = path.as_ref()?;
        let key = format!("{shape:?}|{p}");
        if let Some(i) = self.images.get(&key) { return Some(i.clone()); }
        let img = thumb(Path::new(p), shape)?;
        self.images.insert(key, img.clone());
        Some(img)
    }
    pub(crate) fn pic(&mut self, name: &str, path: &Option<String>, shape: Shape) -> Pic { self.pic_art(name, path, &None, shape) }
    /// ProductPicture: the photo, else the drawn art / emoji (ArtTile), else the name's gradient with its initial.
    pub(crate) fn pic_art(&mut self, name: &str, path: &Option<String>, art: &Option<String>, shape: Shape) -> Pic {
        let (c1, c2) = tint(name);
        let mut img = self.image(path, shape);
        let mut emoji = None;
        if img.is_none() { if let Some(a) = art {
            let key = format!("{shape:?}|art:{a}");
            if let Some(i) = self.images.get(&key) { if ART_KEYS.contains(&a.as_str()) { img = Some(i.clone()) } else { emoji = Some(i.clone()) } }
            else if let Some(i) = art_image(a, shape) { self.images.insert(key, i.clone()); img = Some(i); }
            else if let Some(i) = emoji_image(a) { self.images.insert(key, i.clone()); emoji = Some(i); }
        } }
        let letter = name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
        Pic { has_photo: img.is_some(), photo: img.unwrap_or_default(), has_emoji: emoji.is_some(), emoji: emoji.unwrap_or_default(), letter: ss(letter), c1, c2 }
    }

    // ---------- push state to the UI ----------
    pub fn sync(&mut self, ui: &AppWindow) {
        ui.global::<T>().set_lang(ss(&self.lang));
        ui.set_screen(ss(&self.screen));
        ui.set_toast(ss(&self.toast));
        let tot = self.totals();
        let pending = !self.setup_complete();
        // POS
        let pos = ui.global::<Pos>();
        pos.set_setup_pending(pending);
        pos.set_catalog_empty(self.items.is_empty() && self.cats.is_empty());
        pos.set_all_on(self.sel.is_none());
        let tabs: Vec<Tab> = self.cats.iter().map(|c| Tab { id: ss(&c.id), name: ss(self.name_of_cat(c)), art: ss(c.art.clone().unwrap_or_default()), on: self.sel.as_deref() == Some(&c.id) }).collect();
        pos.set_tabs(model(tabs));
        let folder = self.sel.as_ref().and_then(|s| self.cats.iter().find(|c| &c.id == s)).cloned();
        pos.set_folder_open(folder.is_some());
        pos.set_folder_name(ss(folder.as_ref().map(|f| self.name_of_cat(f)).unwrap_or_default()));
        pos.set_folder_art(ss(folder.as_ref().and_then(|f| f.art.clone()).unwrap_or_default()));
        let mut tiles = vec![];
        let visible: Vec<Item> = match &folder { Some(f) => self.items_in(&f.id).into_iter().cloned().collect(), None => self.loose_items().into_iter().cloned().collect() };
        if folder.is_none() {
            for c in self.cats.clone() {
                let name = self.name_of_cat(&c);
                let inside: Vec<Item> = self.items_in(&c.id).into_iter().cloned().collect();
                let peeks: Vec<Pic> = inside.iter().take(3).map(|i| self.pic_art(&i.name, &i.image, &i.art, Shape::Circle)).collect();
                let pic = self.pic(&name, &None, Shape::Tile);
                tiles.push(Tile { kind: 0, id: ss(&c.id), name: ss(&name), sub: ss(i18n::fmt(&self.t("products_count"), &[&inside.len().to_string()])), art: ss(c.art.clone().unwrap_or_default()), pic, count: 0, peeks: model(peeks) });
            }
        }
        for i in &visible {
            let name = self.name_of(i);
            let pic = self.pic_art(&i.name, &i.image, &i.art, Shape::Tile);
            let price = money::format_rd(i.price_minor) + &if i.is_bulk() { format!(" /{}", i.unit.to_lowercase()) } else { String::new() };
            tiles.push(Tile { kind: 1, id: ss(&i.id), name: ss(name), sub: ss(price), art: ss(""), pic, count: self.count_of(&i.id) as i32, peeks: model(vec![]) });
        }
        let blank = Pic::default();
        if folder.is_some() { tiles.push(Tile { kind: 2, id: ss(""), name: ss(self.t("add_product_here")), sub: ss(""), art: ss(""), pic: blank.clone(), count: 0, peeks: model(vec![]) }); }
        tiles.push(Tile { kind: 3, id: ss(""), name: ss(self.t("open_amount")), sub: ss("RD$ ···"), art: ss(""), pic: blank, count: 0, peeks: model(vec![]) });
        pos.set_tiles(model(tiles));
        let rows: Vec<CartRow> = tot.lines.clone().iter().map(|lt| {
            let l = &lt.line;
            let it = l.item_id.as_ref().and_then(|id| self.items.iter().find(|i| &i.id == id));
            let (photo, art) = (it.and_then(|i| i.image.clone()), it.and_then(|i| i.art.clone()));
            let units = l.unit == "UND" && !l.is_open_amount;
            CartRow { key: ss(&l.key), desc: ss(&l.description), amount: ss(money::format_rd(if l.price_includes_tax { lt.charge_minor() } else { lt.net_minor })),
                disc: ss(if lt.shown_discount_minor() > 0 { format!("-{}", money::format_rd(lt.shown_discount_minor())) } else { String::new() }),
                qty: ss(if units { (l.qty_milli / 1000).to_string() } else { money::format_qty(l.qty_milli) + &if l.unit != "UND" { format!(" {}", l.unit.to_lowercase()) } else { String::new() } }),
                units, pic: self.pic_art(&l.description, &photo, &art, Shape::Row) }
        }).collect();
        pos.set_cart(model(rows));
        pos.set_cart_count(self.cart.len() as i32);
        pos.set_discount_text(ss(if tot.discount_minor > 0 { format!("-{}", money::format_rd(tot.discount_minor)) } else { String::new() }));
        pos.set_subtotal_text(ss(money::format_rd(tot.taxable_minor() + tot.exempt_minor)));
        let on_off = |on: bool, v: i64| if on { format!("+{}", money::format_rd(v)) } else { money::format_rd(0) };
        pos.set_itbis_on(self.itbis_on); pos.set_itbis_text(ss(on_off(self.itbis_on, tot.itbis_std_minor)));
        pos.set_itbis16_on(self.itbis16_on); pos.set_itbis16_text(ss(on_off(self.itbis16_on, tot.itbis_red_minor)));
        pos.set_tip_on(self.tip_on); pos.set_tip_text(ss(on_off(self.tip_on, tot.tip_minor)));
        pos.set_total_text(ss(money::format_rd(tot.total_minor())));
        pos.set_pay_text(ss(format!("{} {}", self.t("charge"), money::format_rd(tot.total_minor()))));
        pos.set_can_pay(!self.cart.is_empty());
        // Checkout
        let co = ui.global::<Co>();
        let rem = self.remaining();
        co.set_method(ss(&self.co.method));
        co.set_remaining_label(ss(self.t(if self.paid() > 0 { "remaining" } else { "to_charge" })));
        co.set_remaining_text(ss(money::format_rd(rem)));
        let mut summary = format!("{} {}", self.cart.len(), self.t("items_lc"));
        if tot.shown_discount_minor() > 0 { summary += &format!(" · {} -{}", self.t("discount"), money::format_rd(tot.shown_discount_minor())); }
        if tot.tip_minor > 0 { summary += &format!(" · {} {}", self.t("tip_incl"), money::format_rd(tot.tip_minor)); }
        co.set_summary(ss(summary));
        co.set_exact_text(ss(money::format_rd(rem)));
        co.set_quick_sel(if self.co.typing.is_empty() { self.co.quick_sel } else { -1 });
        co.set_typing(ss(&self.co.typing));
        co.set_short(self.cash_short());
        co.set_change_text(ss(money::format_rd(self.change().abs())));
        co.set_finish_text(ss(format!("{} {}", self.t("finish_sale"), money::format_rd(rem))));
        co.set_finish_enabled(self.can_finish());
        co.set_setup_pending(pending);
        co.set_payments(model(self.co.payments.iter().map(|p| PayLine { method: ss(&p.method), amount: ss(money::format_rd(p.amount_minor)) }).collect()));
        co.set_rnc(ss(&self.co.rnc));
        co.set_rnc_error(ss(if self.rnc_ok() { String::new() } else { self.t("rnc_invalid") }));
        // Receipt
        let (text, data) = self.receipt_text();
        let rc = ui.global::<Rcpt>();
        // The receipt preview shows the real QR where the printer will print it.
        let qr = data.as_ref().and_then(|d| d.qr_url.as_deref()).and_then(|u| qr_image(u, 4));
        let (top, bottom) = match text.split_once("[QR]\n") { Some((a, b)) if qr.is_some() => (a.trim_end_matches(' ').to_string(), b.to_string()), _ => (text.clone(), String::new()) };
        rc.set_text(ss(top)); rc.set_text2(ss(bottom)); rc.set_has_qr(qr.is_some()); rc.set_qr(qr.unwrap_or_default());
        let logo = self.logo_image(); rc.set_has_logo(logo.is_some()); rc.set_logo(logo.unwrap_or_default());
        match data {
            Some(d) if d.encf.is_none() => { rc.set_note(ss(self.t("receipt_pending_note"))); rc.set_note_warn(true); }
            Some(d) => { rc.set_note(ss(format!("e-NCF {} · {}: {}", d.encf.unwrap_or_default(), self.t("state"), self.t(&format!("st_{}", d.ecf_state.unwrap_or_default()))))); rc.set_note_warn(false); }
            None => rc.set_note(ss("")),
        }
        rc.set_msg(ss(&self.receipt_msg));
        // Menu
        let mn = ui.global::<Mn>();
        let entries: Vec<MenuEntry> = MENU.iter().map(|(k, _)| MenuEntry { key: ss(k), label: ss(self.t(k)), icon: menu_icon(ui, k),
            badge: ss(if *k == "dgii_wizard" && pending { self.t("pending_short") } else if *k == "sub_title" && { let g = self.sub_gate(); g.warn || g.blocked } { self.t("sub_badge") } else if *k == "upd_menu" && self.update.is_some() { self.t("upd_new_badge") } else { String::new() }) }).collect();
        mn.set_entries(model(entries));
        mn.set_extra(model(["stock", "ecf_queue", "taxes", "help"].iter().map(|k| MenuEntry { key: ss(k), label: ss(self.t(k)), icon: Image::default(), badge: ss("") }).collect()));
        // About
        ui.global::<Ab>().set_version(ss(VERSION));
        ui.global::<Ab>().set_data_dir(ss(self.data_dir.to_string_lossy()));
        // Open amount
        let oa = ui.global::<Oa>();
        let amt = money::parse_minor(&self.oa_amt).unwrap_or(0);
        oa.set_amt(ss(&self.oa_amt));
        oa.set_amt_text(ss(format!("RD$ {}", if self.oa_amt.is_empty() { "0" } else { &self.oa_amt })));
        oa.set_can_add(amt > 0);
        let ld = ui.global::<Ld>();
        ld.set_open(self.ops.ld.is_some());
        if let Some(d) = &self.ops.ld {
            ld.set_title(ss(self.cart.iter().find(|l| l.key == d.key).map(|l| l.description.clone()).unwrap_or_default()));
            ld.set_qty_text(ss(format!("{}: {}", self.t("qty"), d.qty)));
            ld.set_disc_text(ss(format!("{}: {}{}", self.t("discount"), if d.disc.is_empty() { "0" } else { &d.disc }, if d.pct { "%" } else { "" })));
            ld.set_field(d.field); ld.set_pct(d.pct);
        }
        let iq = ui.global::<Iq>();
        iq.set_open(self.ops.iq.is_some());
        if let Some((id, q)) = self.ops.iq.clone() { if let Some(i) = self.items.iter().find(|i| i.id == id).cloned() {
            let unit = i.unit.to_lowercase(); let m = money::parse_qty_milli(&q).unwrap_or(0);
            let name = self.name_of(&i);
            iq.set_title(ss(&name)); iq.set_pic(self.pic_art(&i.name, &i.image, &i.art, Shape::Tile));
            iq.set_section(ss(format!("{} ({unit})", self.t("how_much"))));
            iq.set_qty_text(ss(format!("{} {unit}", if q.is_empty() { "0" } else { &q })));
            iq.set_price_text(ss(money::format_rd(m * i.price_minor / 1000)));
            iq.set_can_add(m > 0);
        } }
        self.sync_sub(ui);
        self.sync_upd(ui);
        self.sync_more(ui);
        self.sync_extras(ui);
        self.sync_ops(ui);
    }
}

/// Opciones: same tiles and order as Android MenuScreen; "Acerca de" stays last (Slint license notice). Products are still
/// importable from a catalog .zip on the command line (`CajitaRD --import catalogo.zip`).
pub const MENU: [(&str, &str); 14] = [("catalog", "edit"), ("cash", "account_balance_wallet"), ("invoices", "receipt_long"), ("received_invoices", "move_to_inbox"),
    ("sales_history", "history"), ("analytics", "insights"), ("printer", "print"), ("dgii_wizard", "verified_user"), ("sub_title", "workspace_premium"), ("settings", "settings"),
    ("backup_title", "backup"), ("upd_menu", "system_update"), ("guide_title", "menu_book"), ("about", "info")];
/// "Ayuda con configuración": the same illustrated guide (PDF) as the Android app, opened in the browser.
pub const GUIDE_URL: &str = "https://cajitard-relay.cajitard.workers.dev/app/guia-cajitard.pdf";

fn menu_icon(ui: &AppWindow, k: &str) -> Image {
    let i = ui.global::<Icons>();
    match k {
        "catalog" => i.get_edit(), "cash" => i.get_account_balance_wallet(), "invoices" => i.get_receipt_long(), "received_invoices" => i.get_move_to_inbox(),
        "sales_history" => i.get_history(), "analytics" => i.get_insights(), "printer" => i.get_print(), "dgii_wizard" => i.get_verified_user(), "sub_title" => i.get_workspace_premium(),
        "settings" => i.get_settings(), "backup_title" => i.get_backup(), "upd_menu" => i.get_system_update(), "guide_title" => i.get_menu_book(), _ => i.get_info(),
    }
}

/// Wire every UI callback to the shared state. `pick_zip` opens a file dialog (desktop) or returns None (headless).
pub fn wire(ui: &AppWindow, app: Rc<RefCell<App>>, plat: Plat) {
    let (pick_zip, copy) = (plat.pick_zip.clone(), plat.copy.clone());
    let w = ui.as_weak();
    macro_rules! on {
        ($global:ty, $setter:ident, |$a:ident $(, $arg:ident : $ty:ty)*| $body:block) => {{
            let app = app.clone(); let w = w.clone();
            ui.global::<$global>().$setter(move |$($arg: $ty),*| { let ui = w.unwrap(); { let mut $a = app.borrow_mut(); $body; } let mut s = app.borrow_mut(); s.sync(&ui); });
        }};
    }
    ui.global::<T>().on_get(|k, l| ss(i18n::t(&l, &k)));
    on!(Pos, on_select_all, |a| { a.sel = None; });
    on!(Pos, on_select_tab, |a, id: SharedString| { a.sel = Some(id.to_string()); });
    on!(Pos, on_back_to_all, |a| { a.sel = None; });
    let w3 = w.clone();
    on!(Pos, on_tap_tile, |a, kind: i32, id: SharedString| {
        match kind { 0 => a.sel = Some(id.to_string()),
            // Android: a product sold by weight asks "¿Cuánto?" first (ItemDialog); anything else goes straight into the cart
            1 => if a.items.iter().any(|i| i.id == id.as_str() && i.is_bulk()) { a.ops.iq = Some((id.to_string(), String::new())); } else { a.add_item(&id, 1000) }, 2 => { let f = a.sel.clone(); a.new_item(f); } 3 => { a.oa_amt.clear(); w3.unwrap().global::<Oa>().set_open(true); } _ => {} }
    });
    on!(Pos, on_inc, |a, k: SharedString| { if let Some(q) = a.cart.iter().find(|l| l.key == k.as_str()).map(|l| l.qty_milli) { a.set_qty(&k, q + 1000); } });
    on!(Pos, on_dec, |a, k: SharedString| { if let Some(q) = a.cart.iter().find(|l| l.key == k.as_str()).map(|l| l.qty_milli) { a.set_qty(&k, q - 1000); } });
    on!(Pos, on_remove, |a, k: SharedString| { a.set_qty(&k, 0); });
    on!(Pos, on_clear_cart, |a| { a.clear_cart(); });
    on!(Pos, on_toggle_tip, |a| { let on = !a.tip_on; let _ = a.set_tip(on); });
    on!(Pos, on_toggle_itbis, |a| { let on = !a.itbis_on; a.set_itbis(on); });
    on!(Pos, on_toggle_itbis16, |a| { let on = !a.itbis16_on; a.set_itbis16(on); });
    on!(Pos, on_pay, |a| { if !a.cart.is_empty() { a.start_checkout(); } });
    on!(Pos, on_menu, |a| { a.go("menu"); });
    on!(Pos, on_toggle_lang, |a| { let l = if a.lang == "es" { "en" } else { "es" }; a.set_lang(l); });
    { let w5 = w.clone(); on!(Pos, on_configure, |a| { a.open_wizard(&w5.unwrap(), 0); }); }
    { let p = pick_zip.clone(); on!(Pos, on_import_products, |_a| { import_with(&*p); }); }
    { let p = pick_zip.clone(); on!(Cat, on_import, |_a| { import_with(&*p); }); }
    // checkout
    on!(Co, on_back, |a| { a.screen = "pos".into(); });
    on!(Co, on_method_picked, |a, m: SharedString| { a.co.method = m.to_string(); a.co.typing.clear(); a.co.given = None; a.co.quick_sel = -1; });
    on!(Co, on_quick, |a, i: i32| { a.quick(i); });
    on!(Co, on_typed, |a, v: SharedString| { a.co.typing = v.chars().filter(|c| c.is_ascii_digit() || *c == '.').take(10).collect(); });
    { let w2 = w.clone(); on!(Co, on_ref_edited, |a, v: SharedString| {
        // Android PayRefField: letters, digits and '-' only, at most 40
        let f: String = v.chars().filter(|c| c.is_alphanumeric() || *c == '-').take(40).collect();
        if f != v.as_str() { w2.unwrap().global::<Co>().set_pay_ref(ss(&f)); }
        a.co.pay_ref = f;
    }); }
    on!(Co, on_rnc_edited, |a, v: SharedString| { a.co.rnc = v.chars().filter(|c| c.is_ascii_digit()).take(11).collect(); });
    { let w2 = w.clone(); on!(Co, on_apply_discount, |a| { let ui = w2.unwrap(); let co = ui.global::<Co>(); a.apply_discount(&co.get_disc(), co.get_disc_pct()); }); }
    { let w2 = w.clone(); on!(Co, on_split, |a| {
        let ui = w2.unwrap(); let co = ui.global::<Co>();
        a.co.pay_ref = co.get_pay_ref().to_string();
        a.co.split_amt = co.get_split_amt().chars().filter(|c| c.is_ascii_digit() || *c == '.').take(10).collect();
        let n = a.co.payments.len(); a.split();
        if a.co.payments.len() > n { co.set_split_amt(ss("")); co.set_pay_ref(ss("")); co.set_typing(ss("")); }
    }); }
    on!(Co, on_remove_payment, |a, i: i32| { if (i as usize) < a.co.payments.len() { a.co.payments.remove(i as usize); } });
    { let w2 = w.clone(); on!(Co, on_finish, |a| {
        let ui = w2.unwrap(); let co = ui.global::<Co>(); a.co.buyer = co.get_buyer().to_string(); a.co.pay_ref = co.get_pay_ref().to_string();
        if a.can_finish() { if let Err(e) = a.finish() { a.toast = format!("{e}"); } }
    }); }
    // receipt
    on!(Rcpt, on_new_sale, |a| { a.home(); a.sel = None; });
    { let c = copy.clone(); on!(Rcpt, on_copy, |a| { let (t, _) = a.receipt_text(); c(&t); a.receipt_msg = a.t("copied");
        if let Some(id) = &a.last_sale { let _ = crate::ecf::processor::EcfProcessor::mark_delivered(&a.conn, id); } }); } // shared = delivered (Android "Compartir")
    // menu / about
    on!(Mn, on_back, |a| { a.back(); });
    let app_u = app.clone(); let w_u = w.clone();
    let w4 = w.clone();
    { let p = pick_zip.clone(); on!(Mn, on_open, |a, k: SharedString| {
        let _ = (&app_u, &w_u);
        match k.as_str() { "about" => a.go("about"), "dgii_wizard" => a.open_wizard(&w4.unwrap(), 0), "import_products" => { a.home(); import_with(&*p); }
            "upd_menu" => { a.ops.upd_result = 0; a.go("updates"); }
            "backup_title" => { a.ops.bk_msg = None; a.go("backup"); }
            "guide_title" => { match &a.ops.sub.opener { Some(f) => f(GUIDE_URL), None => crate::update::open_url(GUIDE_URL) } }
            k => if !ops::open_menu(&mut a, &w4.unwrap(), k) { a.toast = a.t("soon") } }
    }); }
    on!(Ab, on_back, |a| { a.back(); });
    // open amount
    on!(Oa, on_key, |a, k: SharedString| { a.oa_amt = key_input(&a.oa_amt, &k, 2); });
    // cart line dialog (Android LineDialog)
    on!(Pos, on_edit_line, |a, k: SharedString| {
        if let Some(l) = a.cart.iter().find(|l| l.key == k.as_str()) {
            a.ops.ld = Some(ops::LineEdit { key: k.to_string(), qty: money::format_qty(l.qty_milli).replace(',', ""), disc: String::new(), pct: true, field: 0 });
        }
    });
    on!(Ld, on_key, |a, k: SharedString| { if let Some(d) = a.ops.ld.as_mut() { if d.field == 0 { d.qty = key_input(&d.qty, &k, 3) } else { d.disc = key_input(&d.disc, &k, 2) } } });
    on!(Ld, on_pick, |a, f: i32| { if let Some(d) = a.ops.ld.as_mut() { d.field = f; } });
    on!(Ld, on_set_pct, |a, p: bool| { if let Some(d) = a.ops.ld.as_mut() { d.pct = p; } });
    on!(Ld, on_ok, |a| { if let Some(d) = a.ops.ld.take() { a.apply_line_edit(&d); } });
    on!(Ld, on_remove, |a| { if let Some(d) = a.ops.ld.take() { a.set_qty(&d.key, 0); } });
    // weight dialog (Android ItemDialog for BULK)
    on!(Iq, on_key, |a, k: SharedString| { if let Some(q) = a.ops.iq.as_mut() { q.1 = key_input(&q.1, &k, 3); } });
    on!(Iq, on_add, |a| { if let Some((id, q)) = a.ops.iq.take() { if let Some(m) = money::parse_qty_milli(&q).filter(|m| *m > 0) { a.add_item(&id, m); } } });
    { let w2 = w.clone(); on!(Oa, on_add, |a| {
        let ui = w2.unwrap(); let oa = ui.global::<Oa>();
        if let Some(v) = money::parse_minor(&a.oa_amt).filter(|v| *v > 0) {
            let d = oa.get_desc().trim().to_string(); let desc = if d.is_empty() { a.t("open_amount") } else { d };
            a.add_open_amount(v, &desc, TaxClass::ItbisStandard); // the sale-level ITBIS switch decides the tax
            oa.set_open(false); oa.set_desc(ss("")); a.oa_amt.clear();
        }
    }); }
    { let app = app.clone(); UPDATE_SINK.with(|s| *s.borrow_mut() = Some(Box::new(move |ui: &AppWindow, r, verbose| {
        let mut a = app.borrow_mut();
        if verbose { a.ops.upd_checking = false; }
        match r {
            Ok(Some(e)) => { if verbose { a.ops.upd.dismissed = false; } a.ops.upd_result = 1; a.upd_found(e); }
            Ok(None) => { if verbose { a.ops.upd_result = 1; } }
            Err(_) => { if verbose { a.ops.upd_result = 2; } }
        }
        a.sync(ui);
    }))); }
    ops::wire(ui, app.clone(), plat.clone());
    subscr::wire(ui, app.clone(), plat.clone());
    updui::wire(ui, app.clone());
    more::wire(ui, app.clone(), plat.clone());
    extras::wire(ui, app.clone(), plat.clone());
    dgii::wire(ui, app.clone(), plat.clone());
    // about once a day: look for a newer version again (the prompt waits for an empty sales screen)
    { let (u_app, u_w) = (app.clone(), w.clone()); let daily = Box::leak(Box::new(slint::Timer::default()));
      daily.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(24 * 3600), move || { check_updates(&u_app, &u_w, false); }); }
    // toast auto-hide
    let t_app = app.clone(); let t_w = w.clone();
    let timer = Box::leak(Box::new(slint::Timer::default()));
    timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(3500), move || {
        let Ok(mut a) = t_app.try_borrow_mut() else { return }; if !a.toast.is_empty() { a.toast.clear(); if let Some(ui) = t_w.upgrade() { ui.set_toast(ss("")); } }
    });
}

/// Background check of desktop.json; result comes back on the UI thread.
pub fn check_updates(app: &Rc<RefCell<App>>, w: &slint::Weak<AppWindow>, verbose: bool) {
    let w = w.clone();
    let _ = app; // state is re-read on the UI thread via the window's user data
    std::thread::spawn(move || {
        let r = crate::update::check(VERSION);
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = w.upgrade() { UPDATE_SINK.with(|s| if let Some(f) = s.borrow().as_ref() { f(&ui, r, verbose) }); }
        });
    });
}

type Sink = Box<dyn Fn(&AppWindow, Result<Option<crate::update::Entry>>, bool)>;
thread_local! { static UPDATE_SINK: RefCell<Option<Sink>> = const { RefCell::new(None) }; }

fn import_with(pick: &dyn Fn(ops::Pick)) {
    pick(Box::new(|f| { if let Some(p) = f { dgii::post(move |a| import_apply(a, &p)); } }));
}
fn import_apply(a: &mut App, p: &Path) {
    a.toast = match a.import_zip(p) {
        Ok(r) => i18n::fmt(&a.t("import_done"), &[&(r.added + r.updated).to_string(), &r.folders_total.to_string()])
            + &if r.updated > 0 && r.added == 0 { format!(" {}", a.t("import_no_dupes")) } else { String::new() },
        Err(e) => format!("{}: {e}", a.t("import_failed")),
    };
}
