//! "Cuadre de caja" — port of `data/Cuadre.kt` + `CashRepo` (openWith/close/refunds/cuadre).
use super::repos::{cash_current, cash_current_or_open, cash_ledger, cash_open};
use super::rows::{one, query, scalar, Row};
use crate::core::{ids, money};
use anyhow::{bail, Result};
use chrono::{NaiveDate, TimeZone};
use rusqlite::{params, Connection};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Drawer { pub opening: i64, pub cash_sales: i64, pub cash_refunds: i64, pub other: i64 }
impl Drawer {
    pub fn new(opening: i64, cash_sales: i64, cash_refunds: i64, other: i64) -> Self { Drawer { opening, cash_sales, cash_refunds, other } }
    /// apertura + ventas en efectivo − devoluciones en efectivo (+ old entradas/salidas, if any).
    pub fn expected(&self) -> i64 { expected(self.opening, self.cash_sales, self.cash_refunds, self.other) }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closed { pub closed_at: String, pub expected: i64, pub counted: i64 }
impl Closed { pub fn difference(&self) -> i64 { difference(self.counted, self.expected) } }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefundLine { pub description: String, pub qty_milli: i64, pub unit: Option<String>, pub amount: i64 }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refund {
    pub sale_id: String, pub at: String, pub encf: Option<String>,
    pub original_id: String, pub original_at: String, pub original_encf: Option<String>, pub original_total: i64,
    pub lines: Vec<RefundLine>, pub payments: BTreeMap<String, i64>,
}
impl Refund { pub fn amount(&self) -> i64 { self.payments.values().sum() } }

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub sales_total: i64, pub by_method: BTreeMap<String, i64>, pub tickets: i64,
    pub refunds: Vec<Refund>,
    pub opened_by_user: bool, pub opened_at: Option<String>, pub session_started_before_today: bool,
    pub drawer: Drawer, pub closed: Option<Closed>,
    /// Propina legal of the day (after returns) and the part paid in cash (already inside drawer.cash_sales).
    pub tip: i64, pub tip_cash: i64,
    /// Propina inside today's SALES (`sales_total` is what was collected, propina included).
    pub sales_tip: i64,
}
impl View {
    pub fn is_closed(&self) -> bool { self.closed.is_some() }
    pub fn refunds_total(&self) -> i64 { self.refunds.iter().map(|r| r.amount()).sum() }
    /// "Ventas en el día" without propina — same rule as Reportes "Total vendido": propina belongs to the staff and is shown apart.
    pub fn sales_no_tip(&self) -> i64 { self.sales_total - self.sales_tip }
    /// Sold minus returned, without propina (returned propina is out too) — equals Reportes "Total vendido" for today.
    pub fn net_total(&self) -> i64 { self.sales_total - self.refunds_total() - self.tip }
    /// 1 = invite to open, 3 = ready to count and close, 0 = day done.
    pub fn active_step(&self) -> i32 { if self.closed.is_some() { 0 } else if !self.opened_by_user { 1 } else { 3 } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CuadreResult { Exact, Over, Short }

pub fn expected(opening: i64, cash_sales: i64, cash_refunds: i64, other: i64) -> i64 { opening + cash_sales - cash_refunds + other }
/// counted − expected: positive = sobra, negative = falta.
pub fn difference(counted: i64, expected: i64) -> i64 { counted - expected }
pub fn result(d: i64) -> CuadreResult { if d == 0 { CuadreResult::Exact } else if d > 0 { CuadreResult::Over } else { CuadreResult::Short } }
pub fn sum_type(entries: &[Row], t: &str) -> i64 { entries.iter().filter(|e| e.s("entry_type") == t).map(|e| e.l("amount_minor")).sum() }
/// Splits a session's cash_ledger rows. CLOSING_ADJUSTMENT is the result of a count, not cash that should be there.
pub fn drawer(entries: &[Row]) -> Drawer {
    let voided: i64 = entries.iter().filter(|e| e.s("entry_type") == "REFUND_CASH" && e.s("reason") == "anulada").map(|e| e.l("amount_minor")).sum();
    Drawer::new(sum_type(entries, "OPENING_FLOAT"), sum_type(entries, "SALE_CASH") + voided, -(sum_type(entries, "REFUND_CASH") - voided),
        sum_type(entries, "PAY_IN") + sum_type(entries, "PAY_OUT") + sum_type(entries, "SAFE_DROP"))
}
/// Cash share of a sale's propina: tip × cash paid / (total + tip), rounded.
pub fn tip_cash(tip: i64, grand_total: i64, cash_paid: i64) -> i64 { if tip == 0 || grand_total == 0 { 0 } else { money::div_round(tip * cash_paid, grand_total) } }

pub fn today<Z: TimeZone>(z: &Z) -> NaiveDate { z.timestamp_millis_opt(ids::now_ms()).unwrap().date_naive() }
pub fn local_date<Z: TimeZone>(iso: &str, z: &Z) -> NaiveDate {
    chrono::DateTime::parse_from_rfc3339(iso).map(|d| d.with_timezone(z).date_naive()).unwrap_or_default()
}
/// Instant.toString() of local midnight.
pub fn day_start_utc<Z: TimeZone>(d: NaiveDate, z: &Z) -> String {
    let ms = z.from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap()).earliest().unwrap().timestamp_millis();
    ids::iso_of(ms)
}

pub fn entries(c: &Connection, session: &str) -> Result<Vec<Row>> { query(c, "SELECT * FROM cash_ledger WHERE session_id=? ORDER BY created_at", [session]) }
pub fn expected_of(c: &Connection, session: &str) -> Result<i64> { scalar(c, "SELECT COALESCE(SUM(amount_minor),0) FROM cash_ledger WHERE session_id=?", [session]) }

/// PAY_IN / PAY_OUT / SAFE_DROP: internal, never produce e-CF.
pub fn movement(c: &Connection, typ: &str, amount: i64, reason: Option<&str>) -> Result<()> {
    if !["PAY_IN", "PAY_OUT", "SAFE_DROP"].contains(&typ) || amount <= 0 { bail!("bad movement"); }
    let s = cash_current_or_open(c)?;
    cash_ledger(c, &s, typ, if typ == "PAY_IN" { amount } else { -amount }, None, reason)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseResult { pub expected: i64, pub counted: i64, pub discrepancy: i64 }
pub fn close(c: &mut Connection, counted: i64, note: Option<&str>) -> Result<CloseResult> {
    let tx = c.transaction()?;
    let s = cash_current_or_open(&tx)?;
    let exp = expected_of(&tx, &s)?; let d = counted - exp;
    if d != 0 { cash_ledger(&tx, &s, "CLOSING_ADJUSTMENT", d, None, Some("discrepancy"))?; }
    tx.execute("UPDATE cash_sessions SET closed_at=?, counted_minor=?, expected_minor=?, discrepancy_minor=?, note=? WHERE id=?", params![ids::iso(), counted, exp, d, note, s])?;
    tx.commit()?;
    Ok(CloseResult { expected: exp, counted, discrepancy: d })
}

/// Step 1: "Abrir caja con X". Never required to sell. Append-only OPENING_FLOAT delta; a forgotten automatic session from an earlier day is closed quietly.
pub fn open_with<Z: TimeZone>(c: &mut Connection, amount: i64, z: &Z) -> Result<String> {
    if amount < 0 { bail!("negative"); }
    let tx = c.transaction()?;
    let mut s = one(&tx, "SELECT * FROM cash_sessions WHERE closed_at IS NULL", [])?;
    if let Some(r) = &s {
        if r.str("opened_by_user_at").is_none() && local_date(&r.s("opened_at"), z) < today(z) {
            let id = r.s("id");
            tx.execute("UPDATE cash_sessions SET closed_at=?, expected_minor=?, note='auto' WHERE id=?", params![ids::iso(), expected_of(&tx, &id)?, id])?;
            s = None;
        }
    }
    let now = ids::iso();
    let id = match s {
        None => { let id = cash_open(&tx, amount)?; tx.execute("UPDATE cash_sessions SET opened_by_user_at=? WHERE id=?", params![now, id])?; id }
        Some(r) => {
            let id = r.s("id");
            let delta = amount - sum_type(&entries(&tx, &id)?, "OPENING_FLOAT");
            if delta != 0 { cash_ledger(&tx, &id, "OPENING_FLOAT", delta, None, Some("apertura"))?; }
            tx.execute("UPDATE cash_sessions SET opening_float_minor=?, opened_by_user_at=COALESCE(opened_by_user_at, ?) WHERE id=?", params![amount, now, id])?;
            id
        }
    };
    tx.commit()?;
    Ok(id)
}

/// Devoluciones (REFUND → nota de crédito E34) created in [from, to), newest first, with the original sale.
pub fn refunds(c: &Connection, from: &str, to: &str) -> Result<Vec<Refund>> {
    let rows = query(c, "SELECT r.id, r.created_at, rq.encf, o.id oid, o.created_at oat, o.total_minor + o.tip_minor ototal, oq.encf oencf
        FROM sales r JOIN sales o ON o.id = r.original_sale_id
        LEFT JOIN e_cf_queue rq ON rq.sale_id = r.id LEFT JOIN e_cf_queue oq ON oq.sale_id = o.id
        WHERE r.kind='REFUND' AND r.created_at >= ? AND r.created_at < ? AND rq.voided_at IS NULL
        ORDER BY r.created_at DESC, r.id DESC", [from, to])?;
    rows.into_iter().map(|r| {
        let id = r.s("id");
        let lines = query(c, "SELECT description, qty_milli, unit, net_minor, itbis_minor FROM sale_lines WHERE sale_id=? ORDER BY line_no", [&id])?.into_iter()
            .map(|l| RefundLine { description: l.s("description"), qty_milli: -l.l("qty_milli"), unit: l.str("unit"), amount: -(l.l("net_minor") + l.l("itbis_minor")) }).collect();
        let payments = query(c, "SELECT method, SUM(amount_minor) a FROM payments WHERE sale_id=? GROUP BY method", [&id])?.into_iter().map(|p| (p.s("method"), -p.l("a"))).collect();
        Ok(Refund { sale_id: id, at: r.s("created_at"), encf: r.str("encf"), original_id: r.s("oid"), original_at: r.s("oat"), original_encf: r.str("oencf"),
            original_total: r.l("ototal"), lines, payments })
    }).collect()
}

const LIVE: &str = "NOT IN (SELECT id FROM sales WHERE kind='VOID' UNION SELECT original_sale_id FROM sales WHERE kind='VOID' AND original_sale_id IS NOT NULL)";

/// Everything the Cuadre de caja screen shows.
pub fn cuadre<Z: TimeZone>(c: &Connection, z: &Z) -> Result<View> {
    let td = today(z);
    let from = day_start_utc(td, z); let to = day_start_utc(td.succ_opt().unwrap(), z);
    let mix: BTreeMap<String, i64> = query(c, &format!("SELECT p.method, SUM(p.amount_minor) a FROM payments p JOIN sales s ON s.id=p.sale_id
        WHERE s.kind='SALE' AND s.created_at >= ? AND s.created_at < ? AND s.id {LIVE} GROUP BY p.method"), [&from, &to])?.into_iter().map(|r| (r.s("method"), r.l("a"))).collect();
    let tickets = scalar(c, &format!("SELECT COUNT(*) FROM sales s WHERE kind='SALE' AND s.created_at >= ? AND s.created_at < ? AND s.id {LIVE}"), [&from, &to])?;
    let cur = one(c, "SELECT * FROM cash_sessions WHERE closed_at IS NULL", [])?;
    let last_closed = one(c, "SELECT * FROM cash_sessions WHERE closed_at IS NOT NULL AND counted_minor IS NOT NULL ORDER BY closed_at DESC LIMIT 1", [])?
        .filter(|r| local_date(&r.s("closed_at"), z) == td);
    let closed_today = last_closed.is_some() && cur.as_ref().is_none_or(|c| c.str("opened_by_user_at").is_none());
    let s = if closed_today { last_closed } else { cur };
    let drawer_v = match &s { Some(r) => drawer(&entries(c, &r.s("id"))?), None => Drawer::default() };
    let tip_rows = query(c, &format!("SELECT s.tip_minor t, s.total_minor + s.tip_minor g, (SELECT COALESCE(SUM(p.amount_minor),0) FROM payments p WHERE p.sale_id=s.id AND p.method='CASH') c
        FROM sales s LEFT JOIN e_cf_queue q ON q.sale_id=s.id WHERE s.kind IN ('SALE','REFUND') AND s.tip_minor <> 0
        AND s.created_at >= ? AND s.created_at < ? AND s.id {LIVE} AND (s.kind='SALE' OR q.voided_at IS NULL)"), [&from, &to])?;
    let tip = tip_rows.iter().map(|r| r.l("t")).sum();
    let tipc = tip_rows.iter().map(|r| tip_cash(r.l("t"), r.l("g"), r.l("c"))).sum();
    let sales_tip = scalar(c, &format!("SELECT COALESCE(SUM(s.tip_minor),0) FROM sales s WHERE s.kind='SALE' AND s.created_at >= ? AND s.created_at < ? AND s.id {LIVE}"), [&from, &to])?;
    Ok(View {
        sales_total: mix.values().sum(), by_method: mix, tickets, refunds: refunds(c, &from, &to)?,
        opened_by_user: s.as_ref().is_some_and(|r| r.str("opened_by_user_at").is_some()),
        opened_at: s.as_ref().and_then(|r| r.str("opened_by_user_at").or(r.str("opened_at"))),
        session_started_before_today: s.as_ref().and_then(|r| r.str("opened_at")).is_some_and(|o| local_date(&o, z) < td),
        drawer: drawer_v,
        closed: if closed_today { s.as_ref().map(|r| Closed { closed_at: r.s("closed_at"), expected: r.l("expected_minor"), counted: r.l("counted_minor") }) } else { None },
        tip, tip_cash: tipc, sales_tip,
    })
}

pub fn current(c: &Connection) -> Option<String> { cash_current(c) }

#[cfg(test)]
mod tests {
    //! CuadreTest + PropinaTest.cuadre_shows_tip… with the same values.
    use super::*;
    use crate::core::cart::{self, CartLine, CartTotals, TaxClass, TIP_BP};
    use crate::data::{db, repos::{self, CheckoutRequest, PaymentIn}, sales};
    use chrono_tz::America::Santo_Domingo as Z;

    struct T { c: Connection, n: usize }
    impl T {
        fn new() -> T { T { c: db::open_memory().unwrap(), n: 0 } }
        fn at(&self, d: u32, h: u32, m: u32) { ids::set_now_ms(Z.with_ymd_and_hms(2026, 11, d, h, m, 0).unwrap().timestamp_millis()); }
        fn cart(&self, price: i64) -> CartTotals {
            let bp = repos::rate_bp(&self.c, TaxClass::ItbisStandard, &repos::today());
            cart::totals(&[CartLine::new("k", "Cargo", 1000, price, TaxClass::ItbisStandard, bp).inclusive(true)], None, 0)
        }
        fn pay(&mut self, t: &CartTotals, p: Vec<PaymentIn>, key: Option<&str>) -> String {
            let k = key.map(|s| s.to_string()).unwrap_or_else(|| { self.n += 1; format!("c{}", self.n) });
            repos::checkout(&mut self.c, &CheckoutRequest { idempotency_key: &k, totals: t, payments: &p, buyer_rnc: None, buyer_name: None, note: None }).unwrap()
        }
        fn sell(&mut self, price: i64, method: &str) -> String { let t = self.cart(price); let tm = t.total_minor(); self.pay(&t, vec![PaymentIn::new(method, tm)], None) }
        fn v(&self) -> View { cuadre(&self.c, &Z).unwrap() }
        fn open(&mut self, a: i64) { open_with(&mut self.c, a, &Z).unwrap(); }
        fn cur(&self) -> String { cash_current(&self.c).unwrap() }
    }
    fn m(v: &[(&str, i64)]) -> BTreeMap<String, i64> { v.iter().map(|(k, a)| (k.to_string(), *a)).collect() }

    #[test] fn math() {
        assert_eq!(1_000_00 + 2_500_00 - 300_00, expected(1_000_00, 2_500_00, 300_00, 0));
        assert_eq!(0, expected(0, 0, 0, 0)); assert_eq!(50_00, expected(0, 0, 0, 50_00));
        assert_eq!(0, difference(3_200_00, 3_200_00)); assert_eq!(CuadreResult::Exact, result(0));
        assert_eq!(150_00, difference(3_350_00, 3_200_00)); assert_eq!(CuadreResult::Over, result(150_00));
        assert_eq!(-75_50, difference(3_124_50, 3_200_00)); assert_eq!(CuadreResult::Short, result(-75_50));
        assert_eq!(CuadreResult::Short, result(-1)); assert_eq!(CuadreResult::Over, result(1));
    }
    #[test] fn not_opened_counts_from_zero_and_never_blocks_selling() {
        let mut t = T::new(); t.at(9, 8, 0); cash_current_or_open(&t.c).unwrap();
        t.sell(500_00, "CASH"); t.sell(200_00, "CARD");
        let v = t.v();
        assert!(!v.opened_by_user); assert_eq!(1, v.active_step()); assert!(v.closed.is_none());
        assert_eq!(0, v.drawer.opening); assert_eq!(500_00, v.drawer.cash_sales); assert_eq!(500_00, v.drawer.expected());
        assert_eq!(700_00, v.sales_total); assert_eq!(2, v.tickets); assert_eq!(m(&[("CASH", 500_00), ("CARD", 200_00)]), v.by_method);
    }
    #[test] fn open_sell_refund_close_with_shortage() {
        let mut t = T::new(); t.at(9, 8, 15); cash_current_or_open(&t.c).unwrap(); t.sell(100_00, "CASH");
        t.open(1_000_00);
        t.at(9, 10, 0); let a = t.sell(400_00, "CASH"); t.sell(250_00, "TRANSFER"); t.sell(300_00, "CASH");
        t.at(9, 12, 0); sales::refund(&mut t.c, &a, "CASH", "r1").unwrap();
        let v = t.v();
        assert!(v.opened_by_user); assert_eq!(3, v.active_step());
        assert_eq!(Drawer::new(1_000_00, 800_00, 400_00, 0), v.drawer);
        assert_eq!(1_000_00 + 800_00 - 400_00, v.drawer.expected());
        assert_eq!(expected_of(&t.c, &t.cur()).unwrap(), v.drawer.expected());
        assert_eq!(1_050_00, v.sales_total);
        assert_eq!(m(&[("CASH", 800_00), ("TRANSFER", 250_00)]), v.by_method);
        assert_eq!(Some(&v.drawer.cash_sales), v.by_method.get("CASH"));
        assert_eq!(400_00, v.refunds_total()); assert_eq!(650_00, v.net_total());
        t.at(9, 18, 0); let r = close(&mut t.c, 1_350_00, None).unwrap();
        assert_eq!(-50_00, r.discrepancy);
        let v = t.v();
        assert!(v.is_closed()); assert_eq!(0, v.active_step());
        let cl = v.closed.clone().unwrap();
        assert_eq!(1_400_00, cl.expected); assert_eq!(1_350_00, cl.counted); assert_eq!(-50_00, cl.difference());
        assert_eq!(1_400_00, v.drawer.expected());
        t.at(9, 19, 0); cash_current_or_open(&t.c).unwrap(); t.sell(100_00, "CASH");
        assert!(t.v().is_closed());
    }
    #[test] fn correcting_the_opening_amount_is_append_only() {
        let mut t = T::new(); t.at(9, 8, 0); t.open(1_000_00); t.open(1_500_00); t.open(1_200_00);
        let v = t.v(); assert_eq!(1_200_00, v.drawer.opening); assert_eq!(1_200_00, v.drawer.expected());
        assert_eq!(1, scalar(&t.c, "SELECT COUNT(*) FROM cash_sessions", []).unwrap());
        assert_eq!(3, scalar(&t.c, "SELECT COUNT(*) FROM cash_ledger WHERE entry_type='OPENING_FLOAT' AND session_id=?", [t.cur()]).unwrap());
        assert_eq!(1_200_00, scalar(&t.c, "SELECT opening_float_minor FROM cash_sessions", []).unwrap());
    }
    #[test] fn exact_close_then_open_again_same_day() {
        let mut t = T::new(); t.at(9, 8, 0); t.open(500_00); t.sell(300_00, "CASH");
        t.at(9, 13, 0); assert_eq!(0, close(&mut t.c, 800_00, None).unwrap().discrepancy);
        assert_eq!(CuadreResult::Exact, result(t.v().closed.unwrap().difference()));
        t.at(9, 14, 0); t.open(800_00);
        let v = t.v(); assert!(!v.is_closed()); assert_eq!(800_00, v.drawer.expected()); assert_eq!(3, v.active_step());
    }
    #[test] fn auto_session_from_yesterday_rolls_over_when_opening_today() {
        let mut t = T::new(); t.at(8, 9, 0); cash_current_or_open(&t.c).unwrap(); t.sell(1_000_00, "CASH");
        t.at(9, 8, 0); assert!(t.v().session_started_before_today); assert_eq!(0, t.v().sales_total);
        t.open(300_00);
        let v = t.v(); assert!(!v.session_started_before_today); assert_eq!(300_00, v.drawer.expected());
        let old = one(&t.c, "SELECT * FROM cash_sessions WHERE note='auto'", []).unwrap().unwrap();
        assert!(old.str("closed_at").is_some()); assert!(old.long("counted_minor").is_none()); assert_eq!(1_000_00, old.l("expected_minor"));
        assert_eq!(1, scalar(&t.c, "SELECT COUNT(*) FROM sales WHERE kind='SALE'", []).unwrap());
    }
    #[test] fn yesterdays_close_does_not_show_today() {
        let mut t = T::new(); t.at(8, 8, 0); t.open(0); close(&mut t.c, 0, None).unwrap();
        t.at(9, 8, 0); cash_current_or_open(&t.c).unwrap(); assert!(!t.v().is_closed());
    }
    #[test] fn refunds_list_has_time_original_sale_items_and_money() {
        let mut t = T::new(); t.at(9, 9, 0); t.open(500_00);
        let bp = repos::rate_bp(&t.c, TaxClass::ItbisStandard, &repos::today());
        let tt = cart::totals(&[CartLine::new("a", "Café", 2000, 75_00, TaxClass::ItbisStandard, bp).inclusive(true),
            CartLine::new("b", "Empanada", 1000, 50_00, TaxClass::ItbisStandard, bp).inclusive(true)], None, 0);
        let tm = tt.total_minor();
        let sale = t.pay(&tt, vec![PaymentIn::new("CASH", tm)], Some("s1"));
        t.at(9, 15, 42); let r = sales::refund(&mut t.c, &sale, "CASH", "r1").unwrap();
        let v = t.v();
        assert_eq!(1, v.refunds.len()); let x = &v.refunds[0];
        assert_eq!(r, x.sale_id); assert_eq!(sale, x.original_id); assert_eq!(200_00, x.original_total);
        assert_eq!(ids::iso_of(Z.with_ymd_and_hms(2026, 11, 9, 15, 42, 0).unwrap().timestamp_millis()), x.at);
        let ls: Vec<RefundLine> = x.lines.iter().cloned().map(|mut l| { l.unit = Some("UND".into()); l }).collect();
        assert_eq!(vec![RefundLine { description: "Café".into(), qty_milli: 2000, unit: Some("UND".into()), amount: 150_00 },
            RefundLine { description: "Empanada".into(), qty_milli: 1000, unit: Some("UND".into()), amount: 50_00 }], ls);
        assert_eq!(m(&[("CASH", 200_00)]), x.payments); assert_eq!(200_00, x.amount());
        assert_eq!(Drawer::new(500_00, 200_00, 200_00, 0), v.drawer); assert_eq!(500_00, v.drawer.expected());
        assert_eq!(sales::sale(&t.c, &sale).unwrap().unwrap().s("created_at"), x.original_at);
    }
    #[test] fn card_refund_is_listed_but_does_not_touch_the_cash() {
        let mut t = T::new(); t.at(9, 9, 0); cash_current_or_open(&t.c).unwrap(); let a = t.sell(300_00, "CARD"); t.sell(100_00, "CASH");
        t.at(9, 11, 0); sales::refund(&mut t.c, &a, "CARD", "r1").unwrap();
        let v = t.v();
        assert_eq!(m(&[("CARD", 300_00)]), v.refunds[0].payments);
        assert_eq!(0, v.drawer.cash_refunds); assert_eq!(100_00, v.drawer.expected());
        assert_eq!(400_00, v.sales_total); assert_eq!(100_00, v.net_total());
    }
    #[test] fn only_todays_refunds_newest_first_including_old_sales() {
        let mut t = T::new(); t.at(8, 10, 0); cash_current_or_open(&t.c).unwrap(); let old = t.sell(100_00, "CASH"); let old_too = t.sell(50_00, "CASH");
        t.at(8, 18, 0); sales::refund(&mut t.c, &old_too, "CASH", "r-yesterday").unwrap();
        t.at(9, 9, 0); let b = t.sell(200_00, "CASH");
        t.at(9, 10, 0); sales::refund(&mut t.c, &old, "CASH", "r-old").unwrap();
        t.at(9, 12, 0); sales::refund(&mut t.c, &b, "CASH", "r-b").unwrap();
        let v = t.v();
        assert_eq!(vec![b, old], v.refunds.iter().map(|r| r.original_id.clone()).collect::<Vec<_>>());
        assert_eq!(300_00, v.refunds_total()); assert_eq!(200_00, v.sales_total);
    }
    #[test] fn anulada_in_the_window_is_not_a_devolucion_and_nets_out_of_cash_sales() {
        let mut t = T::new(); t.at(9, 9, 0); t.open(100_00); let s1 = t.sell(300_00, "CASH"); t.sell(50_00, "CASH");
        t.at(9, 10, 0); sales::void_in_window(&mut t.c, &s1, "v1").unwrap();
        let v = t.v();
        assert!(v.refunds.is_empty()); assert_eq!(50_00, v.sales_total);
        assert_eq!(Drawer::new(100_00, 50_00, 0, 0), v.drawer); assert_eq!(150_00, v.drawer.expected());
        assert_eq!(expected_of(&t.c, &t.cur()).unwrap(), v.drawer.expected());
    }
    #[test] fn cuadre_shows_tip_and_cash_tip_is_in_expected() {
        let mut t = T::new();
        ids::set_now_ms(Z.with_ymd_and_hms(2026, 11, 10, 20, 0, 0).unwrap().timestamp_millis());
        t.open(1_000_00);
        let tt = cart::totals(&[CartLine::new("k", "GP Honey", 1000, 35400, TaxClass::ItbisStandard, 1800).inclusive(true)], None, TIP_BP);
        assert_eq!(38400, tt.total_minor());
        t.pay(&tt, vec![PaymentIn::new("CASH", 38400)], Some("a"));
        t.pay(&tt, vec![PaymentIn::new("CARD", 38400)], Some("b"));
        let mix = t.pay(&tt, vec![PaymentIn::new("CASH", 19200), PaymentIn::new("CARD", 19200)], Some("c"));
        let v = t.v();
        assert_eq!(9000, v.tip); assert_eq!(3000 + 1500, v.tip_cash);
        assert_eq!(1_000_00 + 38400 + 19200, v.drawer.expected());
        assert_eq!(3 * 38400, v.sales_total);
        sales::refund(&mut t.c, &mix, "CASH", "r").unwrap();
        let v = t.v();
        assert_eq!(6000, v.tip); assert_eq!(1500, v.tip_cash);
        assert_eq!(1_000_00 + 38400 + 19200 - 38400, v.drawer.expected());
        let t = |k: &str| crate::i18n::t("es", k);
        let sum = crate::fmt::summary_in(&v, &t, "es", &Z);
        assert!(sum.iter().any(|(a, b)| a == "Propina del día" && *b == crate::core::money::format_rd(6000)));
        assert!(sum.iter().any(|(a, _)| a.trim() == "Incluye propina en efectivo"));
    }
}
