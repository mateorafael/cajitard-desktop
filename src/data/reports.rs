//! "Reportes" — port of `data/Reports.kt` + RPeriod/RWindow/fillSeries (ReportsScreen.kt).
use super::rows::{one, query, Row};
use crate::core::{ids, money};
use anyhow::Result;
use chrono::{Datelike, Duration, Months, NaiveDate, TimeZone};
use rusqlite::Connection;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopProduct { pub item_id: Option<String>, pub name: String, pub qty_milli: i64, pub net_minor: i64, pub image: Option<String>, pub art: Option<String> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bucket { pub key: String, pub total_minor: i64, pub tickets: i64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grain { Hour, Day, Month }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonthStats { pub month: String, pub gross_minor: i64, pub discount_minor: i64, pub refunds_minor: i64, pub net_minor: i64, pub itbis_minor: i64,
    pub tickets: i64, pub avg_ticket_minor: i64, pub cogs_minor: Option<i64>, pub payment_mix: Vec<(String, i64)>, pub top_items: Vec<(String, i64, i64)> }

#[derive(Clone, Debug, PartialEq)]
pub struct ReportStats {
    pub label: String, pub from_utc: String, pub to_utc: String, pub base: MonthStats,
    pub total_minor: i64, pub prev_total_minor: i64, pub prev_tickets: i64,
    pub grain: Grain, pub series: Vec<Bucket>, pub hours: Vec<i64>, pub by_category: Vec<(String, i64)>, pub top: Vec<TopProduct>,
    /// Propina legal (after returns). Not part of total_minor: it belongs to the staff.
    pub tip_minor: i64,
}
impl ReportStats {
    pub fn is_empty(&self) -> bool { self.base.tickets == 0 && self.total_minor == 0 && self.base.refunds_minor == 0 }
    pub fn change_pct(&self) -> Option<f64> { (self.prev_total_minor > 0).then(|| (self.total_minor - self.prev_total_minor) as f64 * 100.0 / self.prev_total_minor as f64) }
    pub fn mix(&self) -> BTreeMap<String, i64> { self.base.payment_mix.iter().cloned().collect() }
}

pub mod periods {
    use super::*;
    fn start_ms<Z: TimeZone>(d: NaiveDate, z: &Z) -> i64 { z.from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap()).earliest().unwrap().timestamp_millis() }
    pub fn utc<Z: TimeZone>(d: NaiveDate, z: &Z) -> String { ids::iso_of(start_ms(d, z)) }
    /// Same-length window right before [from, to). If `to` is in the future both windows are cut at "now".
    pub fn previous<Z: TimeZone>(from: NaiveDate, to_excl: NaiveDate, now_ms: i64, z: &Z, by_month: bool) -> (String, String) {
        let f = start_ms(from, z); let t = start_ms(to_excl, z).min(now_ms);
        let pd = if by_month { from - Months::new(1) } else { from - Duration::days((start_ms(to_excl, z) - f) / 86_400_000) };
        let pf = start_ms(pd, z);
        (ids::iso_of(pf), ids::iso_of(pf + (t.max(f) - f)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RPeriod { Today, Yesterday, Week, Month, LastMonth, Custom }
impl RPeriod {
    pub const ALL: [RPeriod; 6] = [RPeriod::Today, RPeriod::Yesterday, RPeriod::Week, RPeriod::Month, RPeriod::LastMonth, RPeriod::Custom];
    pub fn key(self) -> &'static str { ["rp_today", "rp_yesterday", "rp_week", "rp_month", "rp_last_month", "rp_custom"][self as usize] }
}
/// [from, to_excl) in local days + how to compare it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RWindow { pub from: NaiveDate, pub to_excl: NaiveDate, pub by_month: bool }
impl RWindow {
    pub fn days(&self) -> i64 { (self.to_excl - self.from).num_days() }
    pub fn grain(&self) -> Grain { let d = self.days(); if d <= 1 { Grain::Hour } else if d <= 62 { Grain::Day } else { Grain::Month } }
    pub fn of(p: RPeriod, today: NaiveDate, custom: Option<(NaiveDate, NaiveDate)>) -> RWindow {
        let d1 = Duration::days(1);
        match p {
            RPeriod::Today => RWindow { from: today, to_excl: today + d1, by_month: false },
            RPeriod::Yesterday => RWindow { from: today - d1, to_excl: today, by_month: false },
            RPeriod::Week => RWindow { from: today - Duration::days(6), to_excl: today + d1, by_month: false },
            RPeriod::Month => RWindow { from: today.with_day(1).unwrap(), to_excl: today + d1, by_month: true },
            RPeriod::LastMonth => { let f = today.with_day(1).unwrap() - Months::new(1); RWindow { from: f, to_excl: f + Months::new(1), by_month: true } }
            RPeriod::Custom => { let (a, b) = custom.unwrap_or((today, today)); RWindow { from: a.min(b), to_excl: a.max(b) + d1, by_month: false } }
        }
    }
}
/// Fills the gaps between SQL buckets so the chart has one bar per hour/day/month.
pub fn fill_series(w: &RWindow, got: &[Bucket]) -> Vec<Bucket> {
    let m: BTreeMap<&str, &Bucket> = got.iter().map(|b| (b.key.as_str(), b)).collect();
    let keys: Vec<String> = match w.grain() {
        Grain::Hour => (0..24).map(|h| format!("{h:02}")).collect(),
        Grain::Day => (0..w.days()).map(|i| (w.from + Duration::days(i)).to_string()).collect(),
        Grain::Month => {
            let mut v = vec![]; let mut d = w.from.with_day(1).unwrap(); let last = w.to_excl - Duration::days(1);
            while d <= last { v.push(d.format("%Y-%m").to_string()); d = d + Months::new(1); }
            v
        }
    };
    keys.into_iter().map(|k| m.get(k.as_str()).map(|b| (*b).clone()).unwrap_or(Bucket { key: k, total_minor: 0, tickets: 0 })).collect()
}

const LIVE: &str = "NOT IN (SELECT id FROM sales WHERE kind='VOID' UNION SELECT original_sale_id FROM sales WHERE kind='VOID' AND original_sale_id IS NOT NULL)";
fn in_range() -> String { format!("s.created_at >= ? AND s.created_at < ? AND s.id {LIVE}") }

pub fn stats(c: &Connection, label: &str, from: &str, to: &str, prev_from: &str, prev_to: &str, grain: Grain) -> Result<ReportStats> {
    let r = in_range();
    let s = one(c, &format!("SELECT COALESCE(SUM(CASE WHEN kind='SALE' THEN subtotal_minor END),0) g, COALESCE(SUM(CASE WHEN kind='SALE' THEN discount_minor END),0) d,
             COALESCE(SUM(CASE WHEN kind='REFUND' THEN taxable_minor+exempt_minor END),0) r, COALESCE(SUM(taxable_minor+exempt_minor),0) n,
             COALESCE(SUM(itbis_minor),0) i, COALESCE(SUM(CASE WHEN kind='SALE' THEN 1 END),0) c, COALESCE(SUM(CASE WHEN kind='SALE' THEN total_minor END),0) tot,
             COALESCE(SUM(total_minor),0) paid, SUM(cogs_minor) cogs, COALESCE(SUM(tip_minor),0) tip FROM sales s WHERE {r}"), [from, to])?.unwrap_or_default();
    let prev = one(c, &format!("SELECT COALESCE(SUM(total_minor),0) paid, COALESCE(SUM(CASE WHEN kind='SALE' THEN 1 END),0) c FROM sales s WHERE {r}"), [prev_from, prev_to])?.unwrap_or_default();
    let tickets = s.l("c");
    let mix = query(c, &format!("SELECT p.method, SUM(p.amount_minor) a FROM payments p JOIN sales s ON s.id=p.sale_id WHERE {r} GROUP BY p.method ORDER BY a DESC"), [from, to])?
        .into_iter().map(|m| (m.s("method"), m.l("a"))).collect();
    let top = top_products(c, from, to, 10)?;
    let base = MonthStats { month: label.into(), gross_minor: s.l("g"), discount_minor: s.l("d"), refunds_minor: s.l("r"), net_minor: s.l("n"), itbis_minor: s.l("i"), tickets,
        avg_ticket_minor: if tickets == 0 { 0 } else { money::div_round(s.l("tot"), tickets) }, cogs_minor: s.long("cogs"), payment_mix: mix,
        top_items: top.iter().map(|t| (t.name.clone(), t.qty_milli, t.net_minor)).collect() };
    Ok(ReportStats { label: label.into(), from_utc: from.into(), to_utc: to.into(), base, total_minor: s.l("paid"), prev_total_minor: prev.l("paid"), prev_tickets: prev.l("c"),
        grain, series: series(c, from, to, grain)?, hours: hours(c, from, to)?, by_category: by_category(c, from, to)?, top, tip_minor: s.l("tip") })
}

pub fn top_products(c: &Connection, from: &str, to: &str, limit: i64) -> Result<Vec<TopProduct>> {
    Ok(query(c, &format!("SELECT l.item_id, MAX(l.description) d, SUM(l.qty_milli) q, SUM(l.net_minor) n, i.image_path, i.art FROM sale_lines l JOIN sales s ON s.id=l.sale_id
        LEFT JOIN items i ON i.id=l.item_id WHERE {} GROUP BY COALESCE(l.item_id,l.description) HAVING SUM(l.net_minor) > 0 ORDER BY n DESC LIMIT {limit}", in_range()), [from, to])?
        .into_iter().map(|r| TopProduct { item_id: r.str("item_id"), name: r.s("d"), qty_milli: r.l("q"), net_minor: r.l("n"), image: r.str("image_path"), art: r.str("art") }).collect())
}
/// Sales per local hour/day/month (only buckets that have sales; fill_series fills the gaps).
pub fn series(c: &Connection, from: &str, to: &str, grain: Grain) -> Result<Vec<Bucket>> {
    let k = match grain { Grain::Hour => "strftime('%H',s.created_at,'localtime')", Grain::Day => "date(s.created_at,'localtime')", Grain::Month => "strftime('%Y-%m',s.created_at,'localtime')" };
    Ok(query(c, &format!("SELECT {k} k, SUM(s.total_minor) t, SUM(CASE WHEN s.kind='SALE' THEN 1 ELSE 0 END) c FROM sales s WHERE {} GROUP BY k ORDER BY k", in_range()), [from, to])?
        .into_iter().map(|r| Bucket { key: r.s("k"), total_minor: r.l("t"), tickets: r.l("c") }).collect())
}
/// 24 values: what was sold at each local hour (horas pico).
pub fn hours(c: &Connection, from: &str, to: &str) -> Result<Vec<i64>> {
    let mut out = vec![0i64; 24];
    for r in query(c, &format!("SELECT CAST(strftime('%H',s.created_at,'localtime') AS INTEGER) h, SUM(s.total_minor) t FROM sales s WHERE {} AND s.kind='SALE' GROUP BY h", in_range()), [from, to])? {
        if let Some(h) = r.long("h").filter(|h| (0..24).contains(h)) { out[h as usize] = r.l("t"); }
    }
    Ok(out)
}
/// Net sales (pre-ITBIS) per folder; lines without a folder come back with an empty name.
pub fn by_category(c: &Connection, from: &str, to: &str) -> Result<Vec<(String, i64)>> {
    Ok(query(c, &format!("SELECT COALESCE(c.name,'') name, SUM(l.net_minor) n FROM sale_lines l JOIN sales s ON s.id=l.sale_id LEFT JOIN items i ON i.id=l.item_id
        LEFT JOIN categories c ON c.id=i.category_id WHERE {} GROUP BY COALESCE(c.id,'') HAVING SUM(l.net_minor) > 0 ORDER BY n DESC", in_range()), [from, to])?
        .into_iter().map(|r| (r.s("name"), r.l("n"))).collect())
}
pub const SALES_COLS: [&str; 12] = ["created_at", "kind", "encf", "ecf_type", "buyer_rnc", "subtotal_minor", "discount_minor", "taxable_minor", "exempt_minor", "itbis_minor", "total_minor", "state"];
pub fn sales_rows(c: &Connection, from: &str, to: &str) -> Result<Vec<Row>> {
    query(c, &format!("SELECT s.created_at, s.kind, q.encf, s.ecf_type, s.buyer_rnc, s.subtotal_minor, s.discount_minor, s.taxable_minor,
      s.exempt_minor, s.itbis_minor, s.total_minor, q.state FROM sales s LEFT JOIN e_cf_queue q ON q.sale_id=s.id WHERE {} ORDER BY s.created_at", in_range()), [from, to])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cart::{self, CartLine, TaxClass};
    use crate::data::{db, repos::{self, CheckoutRequest, PaymentIn}, sales};
    use chrono::Local;

    fn day() -> NaiveDate { NaiveDate::from_ymd_opt(2026, 3, 10).unwrap() }
    fn at(d: NaiveDate, h: u32) { ids::set_now_ms(Local.from_local_datetime(&d.and_hms_opt(h, 15, 0).unwrap()).earliest().unwrap().timestamp_millis()); }
    struct T { c: Connection, n: usize }
    impl T {
        fn line(&self, desc: &str, price: i64, qty: i64) -> CartLine { CartLine::new(desc, desc, qty, price, TaxClass::ItbisStandard, repos::rate_bp(&self.c, TaxClass::ItbisStandard, &repos::today())) }
        fn sell(&mut self, method: &str, l: Vec<CartLine>) -> (String, i64) {
            let t = cart::totals(&l, None, 0); let k = format!("k{}", self.n); self.n += 1;
            (repos::checkout(&mut self.c, &CheckoutRequest { idempotency_key: &k, totals: &t, payments: &[PaymentIn::new(method, t.total_minor())], buyer_rnc: None, buyer_name: None, note: None }).unwrap(), t.total_minor())
        }
        fn stats(&self, from: NaiveDate, to: NaiveDate, g: Grain) -> ReportStats {
            let (pf, pt) = periods::previous(from, to, chrono::DateTime::parse_from_rfc3339("2100-01-01T00:00:00Z").unwrap().timestamp_millis(), &Local, false);
            stats(&self.c, "x", &periods::utc(from, &Local), &periods::utc(to, &Local), &pf, &pt, g).unwrap()
        }
    }
    fn t() -> T { T { c: db::open_memory().unwrap(), n: 0 } }
    fn d(n: i64) -> Duration { Duration::days(n) }

    #[test] fn empty_period_is_empty() {
        let s = t().stats(day(), day() + d(1), Grain::Hour);
        assert!(s.is_empty()); assert!(s.change_pct().is_none()); assert_eq!(24, s.hours.len()); assert!(s.top.is_empty());
    }
    #[test] fn totals_mix_top_hours_and_comparison() {
        let mut x = t();
        at(day() - d(1), 9); let l = x.line("Café", 5000, 1000); let (_, y) = x.sell("CASH", vec![l]);
        at(day(), 8); let l = x.line("Café", 5000, 2000); let (_, a) = x.sell("CASH", vec![l]);
        at(day(), 13); let l = vec![x.line("Empanada", 7500, 1000), x.line("Café", 5000, 1000)]; let (_, b) = x.sell("CARD", l);
        at(day(), 13); let l = x.line("Refresco", 4000, 1000); let (_, c) = x.sell("TRANSFER", vec![l]);
        let s = x.stats(day(), day() + d(1), Grain::Hour);
        assert_eq!(a + b + c, s.total_minor); assert_eq!(y, s.prev_total_minor); assert_eq!(3, s.base.tickets); assert_eq!(1, s.prev_tickets);
        assert!(((a + b + c - y) as f64 * 100.0 / y as f64 - s.change_pct().unwrap()).abs() < 1e-9);
        assert_eq!(BTreeMap::from([("CASH".to_string(), a), ("CARD".to_string(), b), ("TRANSFER".to_string(), c)]), s.mix());
        assert_eq!("Café", s.top[0].name); assert_eq!(3000, s.top[0].qty_milli); assert_eq!(15000, s.top[0].net_minor);
        assert_eq!(b + c, s.hours[13]); assert_eq!(a, s.hours[8]); assert_eq!(0, s.hours[9]);
        assert_eq!(vec!["08", "13"], s.series.iter().map(|b| b.key.as_str()).collect::<Vec<_>>()); assert_eq!(2, s.series[1].tickets);
        assert_eq!(vec![("".to_string(), 15000 + 7500 + 4000)], s.by_category);
    }
    #[test] fn refunds_and_voids() {
        let mut x = t();
        at(day(), 10); let l = x.line("Café", 5000, 1000); let (id, _a) = x.sell("CASH", vec![l]);
        at(day(), 11); let l = x.line("Pan", 2000, 1000); let (_, b) = x.sell("CASH", vec![l]);
        at(day(), 12); sales::refund(&mut x.c, &id, "CASH", "r1").unwrap();
        let s = x.stats(day(), day() + d(1), Grain::Day);
        assert_eq!(b, s.total_minor); assert_eq!(2, s.base.tickets); assert_ne!(0, s.base.refunds_minor);
        assert_eq!(vec!["Pan"], s.top.iter().map(|t| t.name.as_str()).collect::<Vec<_>>());
    }
    #[test] fn day_series_and_category_breakdown() {
        let mut x = t();
        let cat = ids::uuid_v7(); let now = ids::iso();
        x.c.execute("INSERT INTO categories(id,name,sort_order,created_at,updated_at) VALUES(?,?,0,?,?)", rusqlite::params![cat, "Bebidas", now, now]).unwrap();
        let item = ids::uuid_v7();
        x.c.execute("INSERT INTO items(id,category_id,name,kind,unit,price_minor,tax_class,created_at,updated_at,image_path,art) VALUES(?,?,?,'PRODUCT','UND',4000,'ITBIS_STANDARD',?,?,?,?)",
            rusqlite::params![item, cat, "Refresco", now, now, "/img/r.jpg", "soda"]).unwrap();
        at(day(), 9); let mut l = x.line("Refresco", 4000, 1000); l.item_id = Some(item); x.sell("CASH", vec![l]);
        at(day() + d(2), 9); let l = x.line("Libre", 1000, 1000); x.sell("CASH", vec![l]);
        let s = x.stats(day(), day() + d(3), Grain::Day);
        assert_eq!(vec![day().to_string(), (day() + d(2)).to_string()], s.series.iter().map(|b| b.key.clone()).collect::<Vec<_>>());
        assert_eq!(vec![("Bebidas".to_string(), 4000), ("".to_string(), 1000)], s.by_category);
        let r = s.top.iter().find(|t| t.name == "Refresco").unwrap(); assert_eq!(Some("/img/r.jpg".into()), r.image); assert_eq!(Some("soda".into()), r.art);
        let w = RWindow { from: day(), to_excl: day() + d(3), by_month: false };
        assert_eq!((0..3).map(|i| (day() + d(i)).to_string()).collect::<Vec<_>>(), fill_series(&w, &s.series).into_iter().map(|b| b.key).collect::<Vec<_>>());
        assert_eq!(0, fill_series(&w, &s.series)[1].total_minor);
    }
    #[test] fn windows_and_previous_periods() {
        let ymd = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let today = ymd(2026, 10, 31);
        assert_eq!(RWindow { from: today, to_excl: today + d(1), by_month: false }, RWindow::of(RPeriod::Today, today, None));
        assert_eq!(Grain::Hour, RWindow::of(RPeriod::Yesterday, today, None).grain());
        assert_eq!(7, RWindow::of(RPeriod::Week, today, None).days());
        assert_eq!(ymd(2026, 9, 1), RWindow::of(RPeriod::LastMonth, today, None).from); assert_eq!(ymd(2026, 10, 1), RWindow::of(RPeriod::LastMonth, today, None).to_excl);
        assert_eq!(RWindow { from: ymd(2026, 1, 1), to_excl: ymd(2026, 6, 1), by_month: false }, RWindow::of(RPeriod::Custom, today, Some((ymd(2026, 5, 31), ymd(2026, 1, 1)))));
        assert_eq!(Grain::Month, RWindow::of(RPeriod::Custom, today, Some((ymd(2026, 1, 1), ymd(2026, 5, 31)))).grain());
        let z = Local; let ms = |d: NaiveDate, h: u32| z.from_local_datetime(&d.and_hms_opt(h, 0, 0).unwrap()).earliest().unwrap().timestamp_millis();
        let now = ms(today, 14);
        assert_eq!((ids::iso_of(ms(today - d(1), 0)), ids::iso_of(ms(today - d(1), 14))), periods::previous(today, today + d(1), now, &z, false));
        let (pf, pt) = periods::previous(ymd(2026, 10, 1), today + d(1), now, &z, true);
        assert_eq!(ids::iso_of(ms(ymd(2026, 9, 1), 0)), pf);
        assert!(chrono::DateTime::parse_from_rfc3339(&pt).unwrap().timestamp_millis() > ms(ymd(2026, 9, 30), 0));
    }
}
