//! Correction window, voids and refunds — port of `SalesRepo` (Repos.kt) + `EditCart` (Invoices.kt).
use super::repos::{cash_current, cash_current_or_open, cash_ledger, enqueue, hold_minutes};
use super::rows::{one, query, scalar, Row};
use crate::core::cart::{CartLine, TaxClass};
use crate::core::{ids, money};
use anyhow::{anyhow, bail, Result};
use rusqlite::{params, Connection};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoidResult { Deleted, NumberVoided, CreditNote, AlreadySent, Done }

/// The correction window ("hold") before the queue sends an e-CF to the DGII.
pub mod send_hold {
    pub const KEY: &str = "ecf.holdMin";
    pub const DEFAULT: i64 = 30;
    pub const MAX: i64 = 60;
    pub const CHOICES: [i64; 4] = [0, 10, 30, 60];
    /// Queue states in which nothing has left the device yet.
    pub const UNSENT: [&str; 3] = ["PENDING_SETUP", "BUILT", "SIGNED"];
    pub fn minutes(c: &rusqlite::Connection) -> i64 { super::hold_minutes(c) }
    /// Whole minutes left (rounded up), or None when not holding.
    pub fn minutes_left(hold_until: Option<&str>, now_ms: i64) -> Option<i64> {
        let t = chrono::DateTime::parse_from_rfc3339(hold_until?).ok()?.timestamp_millis();
        let left = t - now_ms;
        (left > 0).then(|| (left + 59_999) / 60_000)
    }
}

/// Can this sale still be edited or deleted? Only while nothing has gone to the DGII (Reglamento 587-24, art. 11).
pub fn correctable(c: &Connection, sale_id: &str) -> Result<bool> {
    let Some(q) = one(c, "SELECT q.state, q.attempts, q.voided_at, s.kind FROM sales s JOIN e_cf_queue q ON q.sale_id=s.id WHERE s.id=?", [sale_id])? else { return Ok(false) };
    Ok(q.s("kind") == "SALE" && q.str("voided_at").is_none() && q.l("attempts") == 0 && send_hold::UNSENT.contains(&q.s("state").as_str())
        && scalar(c, "SELECT COUNT(*) FROM sales WHERE original_sale_id=?", [sale_id])? == 0)
}

/// "Borrar/Anular" inside the window (NO_ENCF → VOID row; ANECF → VOID + number to annul; delivered → automatic NC 34).
pub fn void_in_window(c: &mut Connection, sale_id: &str, key: &str) -> Result<VoidResult> {
    let tx = c.transaction()?;
    let r = void_in_window_in(&tx, sale_id, key)?;
    tx.commit()?;
    Ok(r)
}

/// Body of [void_in_window] inside the caller's transaction (no commit here).
pub fn void_in_window_in(tx: &Connection, sale_id: &str, key: &str) -> Result<VoidResult> {
    let tx = tx;
    if one(&tx, "SELECT id FROM sales WHERE idempotency_key=?", [key])?.is_some() { return Ok(VoidResult::Done); }
    if !correctable(&tx, sale_id)? { return Ok(VoidResult::AlreadySent); }
    let q = one(&tx, "SELECT * FROM e_cf_queue WHERE sale_id=?", [sale_id])?.ok_or_else(|| anyhow!("no queue row"))?;
    let now = ids::iso();
    if q.str("encf").is_some() && q.str("delivered_at").is_some() {
        tx.execute("UPDATE e_cf_queue SET hold_until=NULL, void_mode='NC34', updated_at=? WHERE id=?", params![now, q.s("id")])?;
        let method = one(&tx, "SELECT method FROM payments WHERE sale_id=? ORDER BY amount_minor DESC LIMIT 1", [sale_id])?.map(|r| r.s("method")).unwrap_or_else(|| "CASH".into());
        refund_in(tx, sale_id, &method, key)?;
        return Ok(VoidResult::CreditNote);
    }
    let mode = if q.str("encf").is_none() { "NO_ENCF" } else { "ANECF" };
    tx.execute("UPDATE e_cf_queue SET state='DEAD', voided_at=?, void_mode=?, hold_until=NULL, last_error=NULL, updated_at=? WHERE id=?", params![now, mode, now, q.s("id")])?;
    if let Some(e) = q.str("encf") { tx.execute("UPDATE encf_allocations SET state='VOID_PENDING_ANECF' WHERE encf=?", [e])?; }
    reverse(tx, sale_id, "VOID", key, None)?;
    Ok(if mode == "NO_ENCF" { VoidResult::Deleted } else { VoidResult::NumberVoided })
}

/// Append-only mirror of `original_id` with negative amounts (money back to the drawer, stock back to the shelf).
fn reverse(tx: &Connection, original_id: &str, kind: &str, key: &str, method: Option<&str>) -> Result<String> {
    let o = one(tx, "SELECT * FROM sales WHERE id=? AND kind='SALE'", [original_id])?.ok_or_else(|| anyhow!("sale not found"))?;
    let id = ids::uuid_v7(); let now = ids::iso();
    let pays = query(tx, "SELECT * FROM payments WHERE sale_id=?", [original_id])?;
    let any_cash = method == Some("CASH") || (method.is_none() && pays.iter().any(|p| p.s("method") == "CASH"));
    let session = if any_cash { Some(cash_current_or_open(tx)?) } else { cash_current(tx) };
    tx.execute("INSERT INTO sales(id,idempotency_key,kind,original_sale_id,buyer_rnc,buyer_name,ecf_type,subtotal_minor,discount_minor,taxable_minor,exempt_minor,
        itbis_minor,total_minor,tip_minor,cogs_minor,cash_session_id,created_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![id, key, kind, original_id, o.str("buyer_rnc"), o.str("buyer_name"), if kind == "VOID" { o.l("ecf_type") } else { 34 }, -o.l("subtotal_minor"), -o.l("discount_minor"),
            -o.l("taxable_minor"), -o.l("exempt_minor"), -o.l("itbis_minor"), -o.l("total_minor"), -o.l("tip_minor"), o.long("cogs_minor").map(|v| -v), session, now])?;
    for l in query(tx, "SELECT * FROM sale_lines WHERE sale_id=? ORDER BY line_no", [original_id])? {
        let lid = ids::uuid_v7();
        tx.execute("INSERT INTO sale_lines(id,sale_id,line_no,item_id,is_open_amount,description,unit,qty_milli,unit_price_minor,gross_minor,discount_minor,
            tax_class,tax_rate_bp,itbis_minor,net_minor,unit_cost_minor) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![lid, id, l.long("line_no"), l.str("item_id"), l.long("is_open_amount"), l.str("description"), l.str("unit"), -l.l("qty_milli"),
                l.long("unit_price_minor"), -l.l("gross_minor"), -l.l("discount_minor"), l.str("tax_class"), l.long("tax_rate_bp"),
                -l.l("itbis_minor"), -l.l("net_minor"), l.long("unit_cost_minor")])?;
        if let Some(item) = l.str("item_id") {
            if scalar(tx, "SELECT track_stock FROM items WHERE id=?", [&item])? == 1 {
                tx.execute("INSERT INTO stock_movements(id,item_id,qty_milli,reason,sale_line_id,created_at) VALUES(?,?,?,'REFUND',?,?)", params![ids::uuid_v7(), item, l.long("qty_milli"), lid, now])?;
            }
        }
    }
    if let Some(m) = method {
        let amt = -(o.l("total_minor") + o.l("tip_minor")); // the propina goes back with the return
        tx.execute("INSERT INTO payments(id,sale_id,method,amount_minor,created_at) VALUES(?,?,?,?,?)", params![ids::uuid_v7(), id, m, amt, now])?;
        if m == "CASH" { if let Some(s) = &session { cash_ledger(tx, s, "REFUND_CASH", amt, Some(&id), None)?; } }
    } else {
        for p in &pays { // VOID: give back exactly what was taken, per method
            let amt = -p.l("amount_minor");
            tx.execute("INSERT INTO payments(id,sale_id,method,amount_minor,reference,card_last4,created_at) VALUES(?,?,?,?,?,?,?)",
                params![ids::uuid_v7(), id, p.str("method"), amt, p.str("reference"), p.str("card_last4"), now])?;
            if p.s("method") == "CASH" { if let Some(s) = &session { cash_ledger(tx, s, "REFUND_CASH", amt, Some(&id), Some("anulada"))?; } }
        }
    }
    Ok(id)
}

/// Full refund as a new REFUND sale (append-only) → e-CF 34 referencing the original.
pub fn refund(c: &mut Connection, original_id: &str, method: &str, key: &str) -> Result<String> {
    let tx = c.transaction()?;
    let id = refund_in(&tx, original_id, method, key)?;
    tx.commit()?;
    Ok(id)
}
fn refund_in(tx: &Connection, original_id: &str, method: &str, key: &str) -> Result<String> {
    if let Some(r) = one(tx, "SELECT id FROM sales WHERE idempotency_key=?", [key])? { return Ok(r.s("id")); }
    one(tx, "SELECT id FROM sales WHERE id=? AND kind='SALE'", [original_id])?.ok_or_else(|| anyhow!("sale not found"))?;
    if scalar(tx, "SELECT COUNT(*) FROM sales WHERE original_sale_id=?", [original_id])? != 0 { bail!("already refunded"); }
    if one(tx, "SELECT voided_at FROM e_cf_queue WHERE sale_id=?", [original_id])?.and_then(|r| r.str("voided_at")).is_some() { bail!("sale was voided"); }
    // A credit note must never reach the DGII before the invoice it modifies: release the invoice's correction window.
    tx.execute("UPDATE e_cf_queue SET hold_until=NULL, updated_at=? WHERE sale_id=? AND hold_until IS NOT NULL", params![ids::iso(), original_id])?;
    let id = reverse(tx, original_id, "REFUND", key, Some(method))?;
    let t = scalar(tx, "SELECT total_minor + tip_minor t FROM sales WHERE id=?", [&id])?;
    enqueue(tx, &id, 34, t)?;
    Ok(id)
}

pub fn recent(c: &Connection, limit: i64) -> Result<Vec<Row>> {
    query(c, "SELECT s.*, q.encf, q.state AS ecf_state FROM sales s LEFT JOIN e_cf_queue q ON q.sale_id=s.id ORDER BY s.created_at DESC LIMIT ?", [limit])
}
pub fn sale(c: &Connection, id: &str) -> Result<Option<Row>> { one(c, "SELECT * FROM sales WHERE id=?", [id]) }
pub fn lines(c: &Connection, id: &str) -> Result<Vec<Row>> { query(c, "SELECT * FROM sale_lines WHERE sale_id=? ORDER BY line_no", [id]) }
pub fn payments(c: &Connection, id: &str) -> Result<Vec<Row>> { query(c, "SELECT * FROM payments WHERE sale_id=?", [id]) }

/// "Editar": rebuilds a cart from a saved sale so the corrected sale charges the same per line (discounts folded into the price).
/// The price is the pre-ITBIS net: the sale-level ITBIS toggle adds the tax back on top (EditCart.fromLines, 0.9.20).
pub fn edit_cart(lines: &[Row]) -> Vec<CartLine> {
    lines.iter().map(|l| {
        let qty = l.l("qty_milli"); let net = l.l("net_minor");
        // Folding the discount into the unit price can be a cent off (e.g. 3 × 33.33 − 10%): then keep the price and carry the exact discount.
        let folded = money::div_round(net * 1000, qty);
        let unit = l.long("unit_price_minor").unwrap_or(folded); let gross = l.long("gross_minor").unwrap_or(net);
        let fold_ok = money::extend(qty, folded) == net || money::extend(qty, unit) != gross || gross < net;
        let mut c = CartLine::new(&ids::uuid_v7(), &l.s("description"), qty, if fold_ok { folded } else { unit },
            TaxClass::parse(&l.s("tax_class")).unwrap_or(TaxClass::ItbisStandard), l.l("tax_rate_bp") as i32)
            .with_discount(if fold_ok { None } else { Some(crate::core::cart::Discount::Amount(gross - net)) });
        c.item_id = l.str("item_id"); c.unit = l.str("unit").unwrap_or_else(|| "UND".into());
        c.unit_cost_minor = l.long("unit_cost_minor"); c.is_open_amount = l.l("is_open_amount") == 1;
        c
    }).collect()
}

#[allow(dead_code)]
fn _hold(c: &Connection) -> i64 { hold_minutes(c) }

#[cfg(test)]
mod tests {
    //! HoldTest (the parts that don't need the e-CF processor; those come with phase 3) + PropinaTest refund.
    use super::*;
    use crate::core::cart::{self, TIP_BP};
    use crate::data::{db, repos::{self, CheckoutRequest, PaymentIn}};
    const MIN: i64 = 60_000;
    fn sell(c: &mut Connection, key: &str, price: i64) -> String {
        let t = cart::totals(&[CartLine::new("a", "Pan", 2000, price, TaxClass::ItbisStandard, 1800)], None, 0);
        repos::checkout(c, &CheckoutRequest { idempotency_key: key, totals: &t, payments: &[PaymentIn::new("CASH", t.total_minor())], buyer_rnc: None, buyer_name: None, note: None }).unwrap()
    }
    fn q(c: &Connection, s: &str) -> Row { one(c, "SELECT * FROM e_cf_queue WHERE sale_id=?", [s]).unwrap().unwrap() }
    fn cash(c: &Connection) -> i64 { scalar(c, "SELECT COALESCE(SUM(amount_minor),0) FROM cash_ledger", []).unwrap() }

    #[test] fn default_30_min_hold_and_settings() {
        let mut c = db::open_memory().unwrap();
        assert_eq!(30, send_hold::minutes(&c));
        repos::set_setting(&c, send_hold::KEY, Some("999")).unwrap(); assert_eq!(60, send_hold::minutes(&c));
        repos::set_setting(&c, send_hold::KEY, Some("0")).unwrap(); let s = sell(&mut c, "a", 7500); assert!(q(&c, &s).str("hold_until").is_none());
        assert_eq!(Some(23), send_hold::minutes_left(Some(&ids::iso_of(1_000_000 + 22 * MIN + 5_000)), 1_000_000));
        assert_eq!(None, send_hold::minutes_left(Some(&ids::iso_of(1_000)), 2_000));
    }
    #[test] fn delete_before_numbering_consumes_nothing() {
        let mut c = db::open_memory().unwrap();
        let s = sell(&mut c, "a", 7500);
        assert!(cash(&c) > 0);
        assert_eq!(VoidResult::Deleted, void_in_window(&mut c, &s, "v1").unwrap());
        assert_eq!(VoidResult::Done, void_in_window(&mut c, &s, "v1").unwrap());
        assert_eq!(0, cash(&c)); assert_eq!("NO_ENCF", q(&c, &s).s("void_mode"));
        let f = crate::data::invoices::InvFilter::new("2000-01-01T00:00:00.000Z", "2100-01-01T00:00:00.000Z");
        let p = crate::data::invoices::page(&c, &f, 60, 0).unwrap();
        assert_eq!(1, p.len()); assert_eq!(crate::data::invoices::InvStatus::Voided, p[0].status());
        let sm = crate::data::invoices::summary(&c, &f).unwrap(); assert_eq!(0, sm.count); assert_eq!(0, sm.sold_minor);
    }
    #[test] fn edit_replaces_within_window() {
        let mut c = db::open_memory().unwrap();
        let a = sell(&mut c, "a", 7500);
        let cart = edit_cart(&lines(&c, &a).unwrap());
        assert_eq!(cart::totals(&cart, None, 0).total_minor(), sale(&c, &a).unwrap().unwrap().l("total_minor"));
        let more: Vec<CartLine> = cart.into_iter().map(|mut l| { l.qty_milli = 3000; l }).collect();
        let t = cart::totals(&more, None, 0);
        let b = repos::checkout(&mut c, &CheckoutRequest { idempotency_key: "b", totals: &t, payments: &[PaymentIn::new("CASH", t.total_minor())], buyer_rnc: None, buyer_name: None, note: None }).unwrap();
        assert_eq!(VoidResult::Deleted, void_in_window(&mut c, &a, &format!("edit-{b}")).unwrap());
        assert_eq!(t.total_minor(), cash(&c));
    }
    #[test] fn blocked_after_sending() {
        let mut c = db::open_memory().unwrap();
        let a = sell(&mut c, "a", 7500);
        c.execute("UPDATE e_cf_queue SET state='SUBMITTED', attempts=1 WHERE sale_id=?", [&a]).unwrap();
        assert!(!correctable(&c, &a).unwrap());
        assert_eq!(VoidResult::AlreadySent, void_in_window(&mut c, &a, "v").unwrap());
        assert!(q(&c, &a).str("void_mode").is_none());
    }
    #[test] fn refund_of_held_sale_releases_hold_so_nc_never_goes_first() {
        let mut c = db::open_memory().unwrap();
        let a = sell(&mut c, "a", 7500);
        assert!(q(&c, &a).str("hold_until").is_some());
        let r = refund(&mut c, &a, "CASH", "r").unwrap();
        assert!(q(&c, &a).str("hold_until").is_none()); assert!(q(&c, &r).str("hold_until").is_none());
        assert_eq!(34, q(&c, &r).l("ecf_type"));
        assert!(refund(&mut c, &a, "CASH", "r2").is_err()); // already refunded
        assert_eq!(r, refund(&mut c, &a, "CASH", "r").unwrap()); // idempotent
    }
    #[test] fn sale_stores_tip_apart_and_refund_gives_it_back() {
        let mut c = db::open_memory().unwrap();
        let l = CartLine::new("k", "GP Honey", 2000, 35400, TaxClass::ItbisStandard, 1800).inclusive(true);
        let t = cart::totals(&[l], None, TIP_BP);
        let mut p = PaymentIn::new("CASH", 76800); p.tendered_minor = Some(100000);
        let id = repos::checkout(&mut c, &CheckoutRequest { idempotency_key: "k1", totals: &t, payments: &[p], buyer_rnc: None, buyer_name: None, note: None }).unwrap();
        let s = sale(&c, &id).unwrap().unwrap();
        assert_eq!(70800, s.l("total_minor")); assert_eq!(6000, s.l("tip_minor"));
        let r = refund(&mut c, &id, "CASH", "r1").unwrap();
        let rs = sale(&c, &r).unwrap().unwrap();
        assert_eq!(-6000, rs.l("tip_minor")); assert_eq!(-70800, rs.l("total_minor"));
        assert_eq!(-76800, payments(&c, &r).unwrap().iter().map(|p| p.l("amount_minor")).sum::<i64>());
    }
}
