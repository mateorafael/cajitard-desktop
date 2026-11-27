//! Repositories ported from `data/Repos.kt`. Same SQL, same invariants (append-only sales, idempotent checkout).
use crate::core::cart::{CartTotals, TaxClass};
use crate::core::{ids, money};
use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension};

// ---------------- Settings ----------------
pub fn setting(c: &Connection, k: &str) -> Option<String> {
    c.query_row("SELECT value FROM app_settings WHERE key=?", [k], |r| r.get::<_, Option<String>>(0)).optional().ok().flatten().flatten()
}
pub fn set_setting(c: &Connection, k: &str, v: Option<&str>) -> Result<()> {
    c.execute("INSERT INTO app_settings(key,value,updated_at) VALUES(?,?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
        params![k, v, ids::iso()])?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Business { pub legal_name: String, pub trade_name: Option<String>, pub rnc: String, pub address: Option<String>, pub phone: Option<String>, pub env: String }
pub fn business(c: &Connection) -> Option<Business> {
    c.query_row("SELECT legal_name,trade_name,rnc,address,phone,ecf_environment FROM business_profile WHERE id=1", [], |r| Ok(Business {
        legal_name: r.get(0)?, trade_name: r.get(1)?, rnc: r.get(2)?, address: r.get(3)?, phone: r.get(4)?, env: r.get(5)? })).optional().ok().flatten()
}
pub fn save_business(c: &Connection, b: &Business) -> Result<()> {
    c.execute("INSERT INTO business_profile(id,legal_name,trade_name,rnc,address,phone,ecf_environment,updated_at) VALUES(1,?,?,?,?,?,?,?)
        ON CONFLICT(id) DO UPDATE SET legal_name=excluded.legal_name,trade_name=excluded.trade_name,rnc=excluded.rnc,
        address=excluded.address,phone=excluded.phone,ecf_environment=excluded.ecf_environment,updated_at=excluded.updated_at",
        params![b.legal_name, b.trade_name, b.rnc, b.address, b.phone, b.env, ids::iso()])?;
    Ok(())
}

// ---------------- Fiscal parameters ----------------
pub fn today() -> String { chrono::Local::now().format("%Y-%m-%d").to_string() }
/// Effective-dated lookup: the row whose [from, to) contains `date`.
pub fn rate_bp(c: &Connection, tc: TaxClass, date: &str) -> i32 {
    c.query_row("SELECT int_value FROM fiscal_parameters WHERE param_key=? AND effective_from<=? AND (effective_to IS NULL OR effective_to>?)
        ORDER BY effective_from DESC LIMIT 1", params![tc.name(), date, date], |r| r.get::<_, i64>(0)).map(|v| v as i32).unwrap_or(0)
}
pub fn fc_threshold_minor(c: &Connection, date: &str) -> i64 {
    c.query_row("SELECT int_value FROM fiscal_parameters WHERE param_key='FC_SUMMARY_THRESHOLD' AND effective_from<=? AND (effective_to IS NULL OR effective_to>?)
        ORDER BY effective_from DESC LIMIT 1", params![date, date], |r| r.get(0)).unwrap_or(25_000_000)
}

// ---------------- Catalog ----------------
#[derive(Clone, Debug, PartialEq)]
pub struct Category { pub id: String, pub name: String, pub name_en: Option<String>, pub color: Option<String>, pub sort: i64, pub art: Option<String> }
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String, pub category_id: Option<String>, pub name: String, pub name_en: Option<String>, pub kind: String, pub unit: String,
    pub price_minor: i64, pub price_includes_tax: bool, pub cost_minor: Option<i64>, pub tax_class: TaxClass, pub track_stock: bool, pub sort: i64,
    pub image: Option<String>, pub art: Option<String>, pub description: Option<String>,
}
impl Item {
    pub fn is_bulk(&self) -> bool { self.kind == "BULK" }
    pub fn is_service(&self) -> bool { self.kind == "SERVICE" }
}

pub fn categories(c: &Connection) -> Result<Vec<Category>> {
    let mut st = c.prepare("SELECT id,name,name_en,color,sort_order,art FROM categories WHERE is_active=1 ORDER BY sort_order, name")?;
    let v = st.query_map([], |r| Ok(Category { id: r.get(0)?, name: r.get(1)?, name_en: r.get(2)?, color: r.get(3)?, sort: r.get::<_, Option<i64>>(4)?.unwrap_or(0), art: r.get(5)? }))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}
pub fn upsert_category(c: &Connection, k: &Category) -> Result<()> {
    let now = ids::iso();
    c.execute("INSERT INTO categories(id,name,name_en,color,sort_order,art,created_at,updated_at) VALUES(?,?,?,?,?,?,?,?)
        ON CONFLICT(id) DO UPDATE SET name=excluded.name,name_en=excluded.name_en,color=excluded.color,sort_order=excluded.sort_order,art=excluded.art,updated_at=excluded.updated_at",
        params![k.id, k.name, k.name_en, k.color, k.sort, k.art, now, now])?;
    Ok(())
}

const ITEM_COLS: &str = "id,category_id,name,name_en,kind,unit,price_minor,price_includes_tax,cost_minor,tax_class,track_stock,sort_order,image_path,art,description";
fn map_item(r: &rusqlite::Row) -> rusqlite::Result<Item> {
    Ok(Item { id: r.get(0)?, category_id: r.get(1)?, name: r.get(2)?, name_en: r.get(3)?, kind: r.get(4)?, unit: r.get(5)?, price_minor: r.get(6)?,
        price_includes_tax: r.get::<_, i64>(7)? == 1, cost_minor: r.get(8)?, tax_class: TaxClass::parse(&r.get::<_, String>(9)?).unwrap_or(TaxClass::ItbisStandard),
        track_stock: r.get::<_, i64>(10)? == 1, sort: r.get::<_, Option<i64>>(11)?.unwrap_or(0), image: r.get(12)?, art: r.get(13)?, description: r.get(14)? })
}
pub fn items(c: &Connection) -> Result<Vec<Item>> {
    let mut st = c.prepare(&format!("SELECT {ITEM_COLS} FROM items WHERE is_active=1 ORDER BY sort_order, name"))?;
    let v = st.query_map([], map_item)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}
pub fn item(c: &Connection, id: &str) -> Result<Option<Item>> {
    Ok(c.query_row(&format!("SELECT {ITEM_COLS} FROM items WHERE id=?"), [id], map_item).optional()?)
}
pub fn upsert_item(c: &Connection, i: &Item) -> Result<()> {
    let now = ids::iso();
    c.execute("INSERT INTO items(id,category_id,name,name_en,kind,unit,price_minor,price_includes_tax,cost_minor,tax_class,track_stock,sort_order,image_path,art,description,created_at,updated_at)
        VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET category_id=excluded.category_id,name=excluded.name,name_en=excluded.name_en,
        kind=excluded.kind,unit=excluded.unit,price_minor=excluded.price_minor,price_includes_tax=excluded.price_includes_tax,cost_minor=excluded.cost_minor,
        tax_class=excluded.tax_class,track_stock=excluded.track_stock,sort_order=excluded.sort_order,image_path=excluded.image_path,art=excluded.art,description=excluded.description,updated_at=excluded.updated_at",
        params![i.id, i.category_id, i.name, i.name_en, i.kind, i.unit, i.price_minor, i.price_includes_tax, i.cost_minor, i.tax_class.name(), i.track_stock, i.sort,
            i.image, i.art, i.description, now, now])?;
    Ok(())
}

/// First-run sample catalog (prices include 18% ITBIS). Idempotent: does nothing if any item exists.
pub fn load_demo(c: &mut Connection) -> Result<usize> {
    let tx = c.transaction()?;
    let n: i64 = tx.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))?;
    if n > 0 { return Ok(0); }
    let (drinks, food, grocery) = (ids::uuid_v7(), ids::uuid_v7(), ids::uuid_v7());
    upsert_category(&tx, &Category { id: drinks.clone(), name: "Bebidas".into(), name_en: Some("Drinks".into()), color: None, sort: 0, art: Some("drinks".into()) })?;
    upsert_category(&tx, &Category { id: food.clone(), name: "Comida".into(), name_en: Some("Food".into()), color: None, sort: 1, art: Some("food".into()) })?;
    upsert_category(&tx, &Category { id: grocery.clone(), name: "Colmado".into(), name_en: Some("Groceries".into()), color: None, sort: 2, art: Some("grocery".into()) })?;
    let demo = [("Café", "Coffee", &drinks, 5000, "coffee"), ("Refresco", "Soda", &drinks, 6000, "soda"), ("Pan", "Bread", &food, 1000, "bread"),
        ("Empanada", "Empanada", &food, 7500, "empanada"), ("Guineo", "Banana", &grocery, 1500, "banana"), ("Arroz (lb)", "Rice (lb)", &grocery, 4500, "rice")];
    for (i, (es, en, cat, price, art)) in demo.iter().enumerate() {
        let bulk = *art == "rice";
        upsert_item(&tx, &Item { id: ids::uuid_v7(), category_id: Some((*cat).clone()), name: (*es).into(), name_en: Some((*en).into()),
            kind: if bulk { "BULK" } else { "PRODUCT" }.into(), unit: if bulk { "LB" } else { "UND" }.into(), price_minor: *price, price_includes_tax: true,
            cost_minor: None, tax_class: if bulk { TaxClass::ItbisExempt } else { TaxClass::ItbisStandard }, track_stock: false, sort: i as i64,
            image: None, art: Some((*art).into()), description: None })?;
    }
    tx.commit()?;
    Ok(demo.len())
}

// ---------------- Cash ----------------
pub fn cash_current(c: &Connection) -> Option<String> {
    c.query_row("SELECT id FROM cash_sessions WHERE closed_at IS NULL", [], |r| r.get(0)).optional().ok().flatten()
}
pub fn cash_open(c: &Connection, float_minor: i64) -> Result<String> {
    if cash_current(c).is_some() { bail!("session already open"); }
    let id = ids::uuid_v7();
    c.execute("INSERT INTO cash_sessions(id,opened_at,opening_float_minor) VALUES(?,?,?)", params![id, ids::iso(), float_minor])?;
    cash_ledger(c, &id, "OPENING_FLOAT", float_minor, None, None)?;
    Ok(id)
}
pub fn cash_current_or_open(c: &Connection) -> Result<String> { match cash_current(c) { Some(s) => Ok(s), None => cash_open(c, 0) } }
pub fn cash_ledger(c: &Connection, session: &str, typ: &str, amount: i64, sale_id: Option<&str>, reason: Option<&str>) -> Result<()> {
    c.execute("INSERT INTO cash_ledger(id,session_id,entry_type,amount_minor,sale_id,reason,created_at) VALUES(?,?,?,?,?,?,?)",
        params![ids::uuid_v7(), session, typ, amount, sale_id, reason, ids::iso()])?;
    Ok(())
}

// ---------------- Sales / checkout ----------------
#[derive(Clone, Debug, PartialEq)]
pub struct PaymentIn { pub method: String, pub amount_minor: i64, pub tendered_minor: Option<i64>, pub reference: Option<String>, pub last4: Option<String> }
impl PaymentIn { pub fn new(method: &str, amount: i64) -> Self { PaymentIn { method: method.into(), amount_minor: amount, tendered_minor: None, reference: None, last4: None } } }

pub struct CheckoutRequest<'a> { pub idempotency_key: &'a str, pub totals: &'a CartTotals, pub payments: &'a [PaymentIn], pub buyer_rnc: Option<&'a str>, pub buyer_name: Option<&'a str>, pub note: Option<&'a str> }

/// 31 when the buyer gives an RNC/cédula (crédito fiscal), otherwise 32 (consumo). Refunds are 34.
pub fn ecf_type_for_sale(buyer_rnc: Option<&str>) -> i64 { if buyer_rnc.is_some_and(|r| !r.trim().is_empty()) { 31 } else { 32 } }
/// Type 32 under the threshold is reported by RFCE summary instead of full e-CF reception.
pub fn submission_kind(typ: i64, total_minor: i64, threshold: i64) -> &'static str { if typ == 32 && total_minor < threshold { "RFCE" } else { "ECF" } }

pub const HOLD_KEY: &str = "ecf.holdMin";
pub const HOLD_DEFAULT: i64 = 30;
pub fn hold_minutes(c: &Connection) -> i64 { setting(c, HOLD_KEY).and_then(|v| v.parse().ok()).unwrap_or(HOLD_DEFAULT).clamp(0, 60) }

/// Atomic checkout. Idempotent: the same key returns the existing sale id.
pub fn checkout(c: &mut Connection, req: &CheckoutRequest) -> Result<String> {
    let tx = c.transaction()?;
    let id = checkout_in(&tx, req)?;
    tx.commit()?;
    Ok(id)
}

/// "Editar": the corrected sale replaces the old one (deleted, number voided, or credit note) in ONE transaction.
/// If the old one reached the DGII while the cashier was editing, nothing is charged (None): it would be the same sale twice.
pub fn checkout_replacing(c: &mut Connection, req: &CheckoutRequest, old_sale_id: &str) -> Result<Option<String>> {
    let tx = c.transaction()?;
    if !super::sales::correctable(&tx, old_sale_id)? { return Ok(None); }
    let id = checkout_in(&tx, req)?;
    super::sales::void_in_window_in(&tx, old_sale_id, &format!("edit-{id}"))?;
    tx.commit()?;
    Ok(Some(id))
}

/// Body of [checkout] inside the caller's transaction.
pub fn checkout_in(tx: &Connection, req: &CheckoutRequest) -> Result<String> {
    if let Some(id) = tx.query_row("SELECT id FROM sales WHERE idempotency_key=?", [req.idempotency_key], |r| r.get::<_, String>(0)).optional()? { return Ok(id); }
    let t = req.totals;
    let paid: i64 = req.payments.iter().map(|p| p.amount_minor).sum();
    if paid != t.total_minor() { bail!("payments ({paid}) must equal total ({})", t.total_minor()); }
    let sale_id = ids::uuid_v7(); let now = ids::iso();
    let typ = ecf_type_for_sale(req.buyer_rnc);
    let has_cash = req.payments.iter().any(|p| p.method == "CASH");
    let session = if has_cash { Some(cash_current_or_open(&tx)?) } else { cash_current(&tx) };
    let costs: Vec<i64> = t.lines.iter().filter_map(|lt| lt.line.unit_cost_minor.map(|u| money::extend(lt.line.qty_milli, u))).collect();
    let cogs = (costs.len() == t.lines.len()).then(|| costs.iter().sum::<i64>());
    let buyer = req.buyer_rnc.filter(|r| !r.trim().is_empty());
    tx.execute("INSERT INTO sales(id,idempotency_key,kind,customer_id,buyer_rnc,buyer_name,ecf_type,subtotal_minor,discount_minor,taxable_minor,exempt_minor,
        itbis_minor,total_minor,tip_minor,cogs_minor,cash_session_id,created_at,note) VALUES(?,?,'SALE',NULL,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![sale_id, req.idempotency_key, buyer, req.buyer_name, typ, t.subtotal_minor, t.discount_minor, t.taxable_minor(), t.exempt_minor,
            t.itbis_minor(), t.goods_total_minor(), t.tip_minor, cogs, session, now, req.note])?;
    insert_lines(&tx, &sale_id, t, 1)?;
    for p in req.payments {
        let change = if p.method == "CASH" { p.tendered_minor.map(|tm| tm - p.amount_minor) } else { None };
        tx.execute("INSERT INTO payments(id,sale_id,method,amount_minor,tendered_minor,change_minor,reference,card_last4,created_at) VALUES(?,?,?,?,?,?,?,?,?)",
            params![ids::uuid_v7(), sale_id, p.method, p.amount_minor, p.tendered_minor, change, p.reference, p.last4, now])?;
        if p.method == "CASH" { if let Some(s) = &session { cash_ledger(&tx, s, "SALE_CASH", p.amount_minor, Some(&sale_id), None)?; } }
    }
    enqueue(&tx, &sale_id, typ, t.total_minor())?; // MontoTotal of the e-CF includes the propina
    Ok(sale_id)
}

fn insert_lines(tx: &Connection, sale_id: &str, t: &CartTotals, sign: i64) -> Result<()> {
    for (i, lt) in t.lines.iter().enumerate() {
        let l = &lt.line; let line_id = ids::uuid_v7();
        anyhow::ensure!(l.tax_chosen, "each cart line needs 18%, 16% or Exento");
        let unit_price = if l.price_includes_tax { money::remove_tax(l.unit_price_minor, if l.tax_class == TaxClass::ItbisExempt { 0 } else { l.tax_bp }) } else { l.unit_price_minor };
        tx.execute("INSERT INTO sale_lines(id,sale_id,line_no,item_id,is_open_amount,description,unit,qty_milli,unit_price_minor,gross_minor,discount_minor,
            tax_class,tax_rate_bp,itbis_minor,net_minor,unit_cost_minor) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![line_id, sale_id, i as i64 + 1, l.item_id, l.is_open_amount, l.description, l.unit, sign * l.qty_milli, unit_price, sign * lt.gross_minor,
                sign * lt.discount_minor, l.tax_class.name(), l.tax_bp, sign * lt.itbis_minor, sign * lt.net_minor, l.unit_cost_minor])?;
        for o in &l.options {
            tx.execute("INSERT INTO sale_line_options(id,sale_line_id,option_id,name,price_delta_minor) VALUES(?,?,?,?,?)", params![ids::uuid_v7(), line_id, o.option_id, o.name, o.delta_minor])?;
        }
        if let Some(item_id) = &l.item_id {
            let track: i64 = tx.query_row("SELECT track_stock FROM items WHERE id=?", [item_id], |r| r.get(0)).unwrap_or(0);
            if track == 1 {
                tx.execute("INSERT INTO stock_movements(id,item_id,qty_milli,reason,unit_cost_minor,sale_line_id,created_at) VALUES(?,?,?,?,?,?,?)",
                    params![ids::uuid_v7(), item_id, -sign * l.qty_milli, if sign > 0 { "SALE" } else { "REFUND" }, l.unit_cost_minor, line_id, ids::iso()])?;
            }
        }
    }
    Ok(())
}

pub(crate) fn enqueue(tx: &Connection, sale_id: &str, typ: i64, total_minor: i64) -> Result<()> {
    let env = business(tx).map(|b| b.env).unwrap_or_else(|| "TESTECF".into());
    let kind = submission_kind(typ, total_minor, fc_threshold_minor(tx, &today()));
    let key: String = tx.query_row("SELECT idempotency_key FROM sales WHERE id=?", [sale_id], |r| r.get(0))?;
    // Only sales get the correction window; credit notes go out right after the invoice they modify.
    let hold = if typ == 34 { None } else { Some(hold_minutes(tx)).filter(|m| *m > 0).map(|m| ids::iso_of(ids::now_ms() + m * 60_000)) };
    let now = ids::iso();
    tx.execute("INSERT INTO e_cf_queue(id,sale_id,idempotency_key,environment,ecf_type,encf,submission_kind,state,created_at,updated_at,hold_until)
        VALUES(?,?,?,?,?,NULL,?,'PENDING_SETUP',?,?,?)", params![ids::uuid_v7(), sale_id, key, env, typ, kind, now, now, hold])?;
    Ok(())
}

// ---------------- Reading a sale back (receipt) ----------------
#[derive(Clone, Debug, PartialEq)]
pub struct SaleRow {
    pub id: String, pub kind: String, pub ecf_type: i64, pub buyer_rnc: Option<String>, pub buyer_name: Option<String>, pub created_at: String,
    pub subtotal: i64, pub discount: i64, pub taxable: i64, pub exempt: i64, pub itbis: i64, pub total: i64, pub tip: i64,
}
pub fn sale(c: &Connection, id: &str) -> Result<Option<SaleRow>> {
    Ok(c.query_row("SELECT id,kind,ecf_type,buyer_rnc,buyer_name,created_at,subtotal_minor,discount_minor,taxable_minor,exempt_minor,itbis_minor,total_minor,tip_minor FROM sales WHERE id=?",
        [id], |r| Ok(SaleRow { id: r.get(0)?, kind: r.get(1)?, ecf_type: r.get(2)?, buyer_rnc: r.get(3)?, buyer_name: r.get(4)?, created_at: r.get(5)?,
            subtotal: r.get(6)?, discount: r.get(7)?, taxable: r.get(8)?, exempt: r.get(9)?, itbis: r.get(10)?, total: r.get(11)?, tip: r.get(12)? })).optional()?)
}
#[derive(Clone, Debug, PartialEq)]
pub struct SaleLineRow { pub description: String, pub qty_milli: i64, pub unit_price: i64, pub gross: i64, pub discount: i64, pub net: i64, pub itbis: i64, pub tax_class: String, pub tax_rate_bp: i64 }
pub fn sale_lines(c: &Connection, id: &str) -> Result<Vec<SaleLineRow>> {
    let mut st = c.prepare("SELECT description,qty_milli,unit_price_minor,gross_minor,discount_minor,net_minor,itbis_minor,tax_class,tax_rate_bp FROM sale_lines WHERE sale_id=? ORDER BY line_no")?;
    let v = st.query_map([id], |r| Ok(SaleLineRow { description: r.get(0)?, qty_milli: r.get(1)?, unit_price: r.get(2)?, gross: r.get(3)?, discount: r.get(4)?,
        net: r.get(5)?, itbis: r.get(6)?, tax_class: r.get(7)?, tax_rate_bp: r.get::<_, Option<i64>>(8)?.unwrap_or(0) }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}
#[derive(Clone, Debug, PartialEq)]
pub struct PaymentRow { pub method: String, pub amount: i64, pub change: Option<i64> }
pub fn payments(c: &Connection, id: &str) -> Result<Vec<PaymentRow>> {
    let mut st = c.prepare("SELECT method,amount_minor,change_minor FROM payments WHERE sale_id=? ORDER BY created_at")?;
    let v = st.query_map([id], |r| Ok(PaymentRow { method: r.get(0)?, amount: r.get(1)?, change: r.get(2)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueRow { pub encf: Option<String>, pub state: String, pub qr_url: Option<String>, pub security_code: Option<String>, pub signed_at: Option<String>, pub contingency: bool, pub submission_kind: String, pub hold_until: Option<String> }
pub fn queue_row(c: &Connection, sale_id: &str) -> Result<Option<QueueRow>> {
    Ok(c.query_row("SELECT encf,state,qr_url,security_code,signed_at,is_contingency,submission_kind,hold_until FROM e_cf_queue WHERE sale_id=?", [sale_id], |r| Ok(QueueRow {
        encf: r.get(0)?, state: r.get(1)?, qr_url: r.get(2)?, security_code: r.get(3)?, signed_at: r.get(4)?, contingency: r.get::<_, Option<i64>>(5)?.unwrap_or(0) == 1,
        submission_kind: r.get(6)?, hold_until: r.get(7)? })).optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cart::{self, CartLine, Discount};
    use crate::data::db;

    fn inc(k: &str, qty: i64, price: i64, tc: TaxClass, d: Option<Discount>) -> CartLine {
        let bp = match tc { TaxClass::ItbisStandard => 1800, TaxClass::ItbisReduced => 1600, TaxClass::ItbisExempt => 0 };
        CartLine::new(k, k, qty, price, tc, bp).with_discount(d).inclusive(true)
    }

    /// InclusiveTaxTest.saved_sale_and_ecf_amounts_sum_correctly (sale part; the e-CF part comes with the ecf module).
    #[test] fn saved_sale_amounts_sum_correctly() {
        let mut c = db::open_memory().unwrap();
        save_business(&c, &Business { legal_name: "Colmado Prueba SRL".into(), trade_name: None, rnc: "101000001".into(), address: Some("Calle 1".into()), phone: None, env: "TESTECF".into() }).unwrap();
        let t = cart::totals(&[inc("Café", 2000, 5000, TaxClass::ItbisStandard, None), inc("Empanada", 1000, 7500, TaxClass::ItbisStandard, Some(Discount::Amount(500))),
            inc("Jugo", 1000, 6000, TaxClass::ItbisReduced, None), inc("Arroz", 2500, 4500, TaxClass::ItbisExempt, None)], Some(Discount::Amount(333)), 0);
        let pays = [PaymentIn::new("CASH", t.total_minor())];
        let id = checkout(&mut c, &CheckoutRequest { idempotency_key: "k1", totals: &t, payments: &pays, buyer_rnc: None, buyer_name: None, note: None }).unwrap();
        let s = sale(&c, &id).unwrap().unwrap(); let ls = sale_lines(&c, &id).unwrap();
        assert_eq!(t.total_minor(), s.total);
        assert_eq!(s.total, ls.iter().map(|l| l.net + l.itbis).sum::<i64>());
        assert_eq!(s.itbis, ls.iter().map(|l| l.itbis).sum::<i64>());
        for l in &ls { assert_eq!(l.net, l.gross - l.discount); }
        // idempotent
        let again = checkout(&mut c, &CheckoutRequest { idempotency_key: "k1", totals: &t, payments: &pays, buyer_rnc: None, buyer_name: None, note: None }).unwrap();
        assert_eq!(id, again);
        let q = queue_row(&c, &id).unwrap().unwrap();
        assert_eq!("PENDING_SETUP", q.state); assert_eq!("RFCE", q.submission_kind); assert!(q.hold_until.is_some());
    }

    /// PropinaTest.sale_stores_tip_apart (checkout half).
    #[test] fn sale_stores_tip_apart() {
        let mut c = db::open_memory().unwrap();
        let t = cart::totals(&[inc("Trago", 2000, 35400, TaxClass::ItbisStandard, None)], None, cart::TIP_BP);
        let pays = [PaymentIn::new("CASH", t.total_minor())];
        let id = checkout(&mut c, &CheckoutRequest { idempotency_key: "t1", totals: &t, payments: &pays, buyer_rnc: None, buyer_name: None, note: None }).unwrap();
        let s = sale(&c, &id).unwrap().unwrap();
        assert_eq!(70800, s.total); assert_eq!(6000, s.tip);
        assert_eq!(76800, payments(&c, &id).unwrap().iter().map(|p| p.amount).sum::<i64>());
        let bad = [PaymentIn::new("CASH", 70800)];
        assert!(checkout(&mut c, &CheckoutRequest { idempotency_key: "t2", totals: &t, payments: &bad, buyer_rnc: None, buyer_name: None, note: None }).is_err());
    }

    #[test] fn rates_and_demo() {
        let mut c = db::open_memory().unwrap();
        assert_eq!(1800, rate_bp(&c, TaxClass::ItbisStandard, "2026-11-10")); assert_eq!(1600, rate_bp(&c, TaxClass::ItbisReduced, "2026-11-10"));
        assert_eq!(6, load_demo(&mut c).unwrap()); assert_eq!(0, load_demo(&mut c).unwrap());
        assert_eq!(3, categories(&c).unwrap().len()); assert_eq!(6, items(&c).unwrap().len());
    }
    #[test] fn ecf_type_rules() {
        assert_eq!(31, ecf_type_for_sale(Some("101000001"))); assert_eq!(32, ecf_type_for_sale(None)); assert_eq!(32, ecf_type_for_sale(Some(" ")));
        assert_eq!("RFCE", submission_kind(32, 100, 25_000_000)); assert_eq!("ECF", submission_kind(32, 25_000_000, 25_000_000)); assert_eq!("ECF", submission_kind(31, 1, 25_000_000));
    }
}

// ---------------- Catalog edits + tax rates (CatalogRepo / FiscalRepo) ----------------
pub fn deactivate_item(c: &Connection, id: &str) -> Result<()> { c.execute("UPDATE items SET is_active=0, updated_at=? WHERE id=?", params![ids::iso(), id])?; Ok(()) }
/// Deletes a tipo de producto; its products stay and move to the top level.
pub fn remove_category(c: &mut Connection, id: &str) -> Result<()> {
    let tx = c.transaction()?; let now = ids::iso();
    tx.execute("UPDATE items SET category_id=NULL, updated_at=? WHERE category_id=?", params![now, id])?;
    tx.execute("UPDATE categories SET is_active=0, updated_at=? WHERE id=?", params![now, id])?;
    tx.commit()?; Ok(())
}
pub fn change_rate(c: &mut Connection, tc: TaxClass, bp: i32, from: &str) -> Result<()> {
    let tx = c.transaction()?;
    tx.execute("UPDATE fiscal_parameters SET effective_to=? WHERE param_key=? AND effective_to IS NULL AND effective_from<?", params![from, tc.name(), from])?;
    tx.execute("INSERT INTO fiscal_parameters(id,param_key,int_value,effective_from,created_at) VALUES(?,?,?,?,?)", params![ids::uuid_v7(), tc.name(), bp, from, ids::iso()])?;
    tx.commit()?; Ok(())
}
pub fn rate_history(c: &Connection) -> Result<Vec<super::rows::Row>> { super::rows::query(c, "SELECT * FROM fiscal_parameters ORDER BY param_key, effective_from", []) }

#[cfg(test)]
mod edit_tests {
    use super::*;
    #[test] fn remove_folder_keeps_products_and_rate_change_applies_from_date() {
        let mut c = crate::data::db::open_memory().unwrap();
        load_demo(&mut c).unwrap();
        let cat = categories(&c).unwrap()[0].clone();
        let inside = items(&c).unwrap().into_iter().filter(|i| i.category_id.as_deref() == Some(&cat.id)).count();
        assert!(inside > 0);
        remove_category(&mut c, &cat.id).unwrap();
        assert!(!categories(&c).unwrap().iter().any(|k| k.id == cat.id));
        assert_eq!(0, items(&c).unwrap().iter().filter(|i| i.category_id.as_deref() == Some(&cat.id)).count());
        let first = items(&c).unwrap()[0].id.clone(); let n = items(&c).unwrap().len();
        deactivate_item(&c, &first).unwrap(); assert_eq!(n - 1, items(&c).unwrap().len());
        assert_eq!(1800, rate_bp(&c, TaxClass::ItbisStandard, "2030-01-01"));
        change_rate(&mut c, TaxClass::ItbisStandard, 2000, "2030-01-01").unwrap();
        assert_eq!(1800, rate_bp(&c, TaxClass::ItbisStandard, "2029-12-31")); assert_eq!(2000, rate_bp(&c, TaxClass::ItbisStandard, "2030-01-01"));
    }
}
