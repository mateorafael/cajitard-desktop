//! "Facturas" — port of `data/Invoices.kt` (status buckets, filters, page, summary, export rows, detail).
use super::rows::{one, query, Row};
use super::sales::send_hold;
use crate::core::money;
use anyhow::Result;
use chrono::{Datelike, Duration, NaiveDate, TimeZone, Utc};
use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection};
use std::collections::{BTreeMap, BTreeSet};

/// Status buckets shown to the owner (plain words), mapped from e_cf_queue.state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum InvStatus { Accepted, Pending, Rejected, NotSetup, Voided }
impl InvStatus {
    pub const ALL: [InvStatus; 5] = [InvStatus::Accepted, InvStatus::Pending, InvStatus::Rejected, InvStatus::NotSetup, InvStatus::Voided];
    pub fn states(self) -> &'static [Option<&'static str>] {
        match self {
            InvStatus::Accepted => &[Some("ACCEPTED"), Some("ACCEPTED_CONDITIONAL")],
            InvStatus::Pending => &[Some("BUILT"), Some("SIGNED"), Some("SUBMITTING"), Some("SUBMITTED"), Some("FAILED_RETRYABLE")],
            InvStatus::Rejected => &[Some("REJECTED"), Some("DEAD")],
            InvStatus::NotSetup => &[Some("PENDING_SETUP"), None],
            InvStatus::Voided => &[Some("VOIDED")],
        }
    }
    pub fn of(state: Option<&str>) -> InvStatus { *InvStatus::ALL.iter().find(|s| s.states().contains(&state)).unwrap_or(&InvStatus::Pending) }
    pub fn key(self) -> &'static str { match self { InvStatus::Accepted => "ACCEPTED", InvStatus::Pending => "PENDING", InvStatus::Rejected => "REJECTED", InvStatus::NotSetup => "NOT_SETUP", InvStatus::Voided => "VOIDED" } }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InvFilter { pub from_utc: String, pub to_utc: String, pub status: Option<InvStatus>, pub types: BTreeSet<i64>, pub search: String }
impl InvFilter {
    pub fn new(from: &str, to: &str) -> Self { InvFilter { from_utc: from.into(), to_utc: to.into(), ..Default::default() } }
    pub fn status(mut self, s: Option<InvStatus>) -> Self { self.status = s; self }
    pub fn types(mut self, t: &[i64]) -> Self { self.types = t.iter().copied().collect(); self }
    pub fn search(mut self, s: &str) -> Self { self.search = s.into(); self }
}

#[derive(Clone, Debug, PartialEq)]
pub struct InvRow { pub sale_id: String, pub encf: Option<String>, pub created_at: String, pub typ: i64, pub kind: String, pub buyer_rnc: Option<String>, pub buyer_name: Option<String>,
    pub total_minor: i64, pub itbis_minor: i64, pub state: Option<String>, pub hold_until: Option<String> }
impl InvRow { pub fn status(&self) -> InvStatus { InvStatus::of(self.state.as_deref()) } }

/// Sums of sale_lines (net + itbis), so they reconcile exactly with the invoices. Credit notes apart, as positive amounts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InvSummary { pub count: i64, pub sold_minor: i64, pub itbis18_minor: i64, pub itbis16_minor: i64, pub exempt_minor: i64,
    pub taxed18_minor: i64, pub taxed16_minor: i64, pub credit_notes_minor: i64, pub credit_notes_count: i64 }
impl InvSummary { pub fn itbis_minor(&self) -> i64 { self.itbis18_minor + self.itbis16_minor } }

pub mod range {
    use super::*;
    fn iso<Z: TimeZone>(d: NaiveDate, z: &Z) -> String {
        let t = z.from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap()).earliest().unwrap().with_timezone(&Utc);
        format!("{}.000Z", t.format("%Y-%m-%dT%H:%M:%S"))
    }
    pub fn days<Z: TimeZone>(from: NaiveDate, to_inclusive: NaiveDate, z: &Z) -> (String, String) { (iso(from, z), iso(to_inclusive + Duration::days(1), z)) }
    pub fn today<Z: TimeZone>(now: NaiveDate, z: &Z) -> (String, String) { days(now, now, z) }
    pub fn this_week<Z: TimeZone>(now: NaiveDate, z: &Z) -> (String, String) { days(now - Duration::days(now.weekday().num_days_from_monday() as i64), now, z) }
    pub fn this_month<Z: TimeZone>(now: NaiveDate, z: &Z) -> (String, String) { days(now.with_day(1).unwrap(), now, z) }
    pub fn last_month<Z: TimeZone>(now: NaiveDate, z: &Z) -> (String, String) {
        let first = now.with_day(1).unwrap(); let last = first - Duration::days(1);
        days(last.with_day(1).unwrap(), last, z)
    }
}

const FROM: &str = "FROM sales s LEFT JOIN e_cf_queue q ON q.sale_id = s.id";
/// Queue state as the owner sees it: a sale deleted in its window shows as VOIDED.
const ST: &str = "(CASE WHEN q.voided_at IS NOT NULL THEN 'VOIDED' ELSE q.state END)";

fn where_(f: &InvFilter, with_status: bool) -> (String, Vec<Value>) {
    let mut w: Vec<String> = vec!["s.kind <> 'VOID'".into(), "s.created_at >= ?".into(), "s.created_at < ?".into()];
    let mut a: Vec<Value> = vec![Value::Text(f.from_utc.clone()), Value::Text(f.to_utc.clone())];
    if !f.types.is_empty() {
        w.push(format!("s.ecf_type IN ({})", vec!["?"; f.types.len()].join(",")));
        a.extend(f.types.iter().map(|t| Value::Integer(*t)));
    }
    if let (true, Some(s)) = (with_status, f.status) {
        let st: Vec<&str> = s.states().iter().flatten().copied().collect();
        let mut parts = vec![];
        if !st.is_empty() { parts.push(format!("{ST} IN ({})", vec!["?"; st.len()].join(","))); a.extend(st.iter().map(|x| Value::Text(x.to_string()))); }
        if s.states().contains(&None) { parts.push(format!("{ST} IS NULL")); }
        w.push(format!("({})", parts.join(" OR ")));
    }
    let qs = f.search.trim();
    if !qs.is_empty() {
        let digits: String = qs.chars().filter(|c| c.is_ascii_digit()).collect();
        let mut p = vec!["q.encf LIKE ?", "s.buyer_rnc LIKE ?", "s.buyer_name LIKE ?"];
        a.push(Value::Text(format!("%{}%", qs.to_uppercase()))); a.push(Value::Text(format!("%{}%", if digits.is_empty() { qs } else { &digits }))); a.push(Value::Text(format!("%{qs}%")));
        if let (Some(amt), false) = (money::parse_minor(qs), digits.is_empty()) { p.push("ABS(s.total_minor + s.tip_minor) = ?"); a.push(Value::Integer(amt)); }
        w.push(format!("({})", p.join(" OR ")));
    }
    (w.join(" AND "), a)
}

pub fn page(c: &Connection, f: &InvFilter, limit: i64, offset: i64) -> Result<Vec<InvRow>> {
    let (w, mut a) = where_(f, true);
    a.push(Value::Integer(limit)); a.push(Value::Integer(offset));
    Ok(query(c, &format!("SELECT s.id, q.encf, s.created_at, s.ecf_type, s.kind, s.buyer_rnc, s.buyer_name, s.total_minor + s.tip_minor total_minor, s.itbis_minor, {ST} state, q.hold_until
        {FROM} WHERE {w} ORDER BY s.created_at DESC, s.id DESC LIMIT ? OFFSET ?"), params_from_iter(a))?.into_iter()
        .map(|r| InvRow { sale_id: r.s("id"), encf: r.str("encf"), created_at: r.s("created_at"), typ: r.l("ecf_type"), kind: r.s("kind"), buyer_rnc: r.str("buyer_rnc"),
            buyer_name: r.str("buyer_name"), total_minor: r.l("total_minor"), itbis_minor: r.l("itbis_minor"), state: r.str("state"), hold_until: r.str("hold_until") }).collect())
}

pub fn summary(c: &Connection, f: &InvFilter) -> Result<InvSummary> {
    let (w, a) = where_(f, true);
    let r = one(c, &format!("SELECT COUNT(DISTINCT s.id) n,
          COALESCE(SUM(CASE WHEN s.kind='SALE' THEN l.net_minor + l.itbis_minor END),0) sold,
          COALESCE(SUM(CASE WHEN s.kind='SALE' AND l.tax_class='ITBIS_STANDARD' THEN l.itbis_minor END),0) i18,
          COALESCE(SUM(CASE WHEN s.kind='SALE' AND l.tax_class='ITBIS_REDUCED' THEN l.itbis_minor END),0) i16,
          COALESCE(SUM(CASE WHEN s.kind='SALE' AND l.tax_class='ITBIS_STANDARD' THEN l.net_minor END),0) t18,
          COALESCE(SUM(CASE WHEN s.kind='SALE' AND l.tax_class='ITBIS_REDUCED' THEN l.net_minor END),0) t16,
          COALESCE(SUM(CASE WHEN s.kind='SALE' AND l.tax_class='ITBIS_EXEMPT' THEN l.net_minor END),0) ex,
          COALESCE(-SUM(CASE WHEN s.kind<>'SALE' THEN l.net_minor + l.itbis_minor END),0) cn,
          COUNT(DISTINCT CASE WHEN s.kind<>'SALE' THEN s.id END) cnn
        {FROM} JOIN sale_lines l ON l.sale_id = s.id WHERE {w} AND q.voided_at IS NULL"), params_from_iter(a))?.unwrap_or_default();
    Ok(InvSummary { count: r.l("n"), sold_minor: r.l("sold"), itbis18_minor: r.l("i18"), itbis16_minor: r.l("i16"), exempt_minor: r.l("ex"),
        taxed18_minor: r.l("t18"), taxed16_minor: r.l("t16"), credit_notes_minor: r.l("cn"), credit_notes_count: r.l("cnn") })
}

/// Counts per status chip, honoring every other filter. Key None = all.
pub fn status_counts(c: &Connection, f: &InvFilter) -> Result<BTreeMap<Option<InvStatus>, i64>> {
    let (w, a) = where_(f, false);
    let mut by: BTreeMap<InvStatus, i64> = BTreeMap::new();
    for r in query(c, &format!("SELECT {ST} st, COUNT(*) n {FROM} WHERE {w} GROUP BY 1"), params_from_iter(a))? { *by.entry(InvStatus::of(r.str("st").as_deref())).or_default() += r.l("n"); }
    let mut m: BTreeMap<Option<InvStatus>, i64> = InvStatus::ALL.iter().map(|s| (Some(*s), *by.get(s).unwrap_or(&0))).collect();
    m.insert(None, by.values().sum());
    Ok(m)
}

/// One row per invoice with the per-rate split a contador needs (606/607-style columns).
pub fn export_rows(c: &Connection, f: &InvFilter) -> Result<Vec<Row>> {
    let (w, a) = where_(f, true);
    query(c, &format!("SELECT q.encf, s.ecf_type, s.kind, s.created_at, s.buyer_rnc, s.buyer_name, {ST} state, oq.encf ref_encf,
          SUM(CASE WHEN l.tax_class='ITBIS_STANDARD' THEN l.net_minor ELSE 0 END) t18, SUM(CASE WHEN l.tax_class='ITBIS_STANDARD' THEN l.itbis_minor ELSE 0 END) i18,
          SUM(CASE WHEN l.tax_class='ITBIS_REDUCED' THEN l.net_minor ELSE 0 END) t16, SUM(CASE WHEN l.tax_class='ITBIS_REDUCED' THEN l.itbis_minor ELSE 0 END) i16,
          SUM(CASE WHEN l.tax_class='ITBIS_EXEMPT' THEN l.net_minor ELSE 0 END) ex, SUM(l.itbis_minor) itbis, SUM(l.net_minor + l.itbis_minor) total
        {FROM} JOIN sale_lines l ON l.sale_id = s.id LEFT JOIN e_cf_queue oq ON oq.sale_id = s.original_sale_id
        WHERE {w} AND q.voided_at IS NULL GROUP BY s.id ORDER BY s.created_at, s.id"), params_from_iter(a))
}

#[derive(Clone, Debug)]
pub struct InvDetail { pub sale: Row, pub lines: Vec<Row>, pub history: Vec<(String, String)> }
impl InvDetail {
    pub fn state(&self) -> Option<String> { self.sale.str("state") }
    pub fn can_retry(&self) -> bool { matches!(self.state().as_deref(), Some("FAILED_RETRYABLE" | "PENDING_SETUP" | "BUILT" | "SIGNED")) }
    pub fn hold_until(&self) -> Option<String> { self.sale.str("hold_until") }
    /// Edit / delete allowed: an unsent sale (sales::correctable is the authoritative check).
    pub fn can_correct(&self) -> bool { self.sale.s("kind") == "SALE" && self.sale.l("attempts") == 0 && self.state().is_some_and(|s| send_hold::UNSENT.contains(&s.as_str())) }
    pub fn delivered(&self) -> bool { self.sale.str("delivered_at").is_some() && self.sale.str("encf").is_some() }
}
pub fn detail(c: &Connection, sale_id: &str) -> Result<Option<InvDetail>> {
    let Some(s) = one(c, &format!("SELECT s.*, q.id qid, q.encf, {ST} state, q.hold_until, q.delivered_at, q.void_mode, q.qr_url, q.security_code, q.last_error, q.attempts, q.signed_at, q.created_at q_created, q.updated_at q_updated, q.track_id {FROM} WHERE s.id=?"), [sale_id])? else { return Ok(None) };
    let lines = query(c, "SELECT * FROM sale_lines WHERE sale_id=? ORDER BY line_no", [sale_id])?;
    let mut hist = vec![(s.s("created_at"), "created".to_string())];
    if let Some(x) = s.str("signed_at") { hist.push((x, "signed".into())); }
    if let Some(q) = s.str("qid") {
        for a in query(c, "SELECT operation, http_status, error, started_at FROM e_cf_attempts WHERE queue_id=? ORDER BY started_at", [q])? {
            hist.push((a.s("started_at"), format!("att_{}|{}", a.s("operation"), a.str("error").or(a.str("http_status")).unwrap_or_default())));
        }
    }
    if let Some(u) = s.str("q_updated") { hist.push((u, format!("state_{}", s.s("state")))); }
    hist.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Some(InvDetail { sale: s, lines, history: hist }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cart::{self, CartLine, Discount, TaxClass};
    use crate::core::ids;
    use crate::data::rows::scalar;
    use crate::data::{db, repos::{self, CheckoutRequest, PaymentIn}, sales};
    use chrono_tz::America::New_York as NY;
    use rand::{rngs::StdRng, Rng, SeedableRng};

    fn all() -> InvFilter { InvFilter::new("2000-01-01T00:00:00.000Z", "2100-01-01T00:00:00.000Z") }
    fn bp(c: &Connection, tc: TaxClass) -> i32 { repos::rate_bp(c, tc, &repos::today()) }
    fn line(c: &Connection, k: &str, qty: i64, price: i64, tc: TaxClass, inc: bool, d: Option<Discount>) -> CartLine {
        CartLine::new(k, k, qty, price, tc, bp(c, tc)).inclusive(inc).with_discount(d)
    }
    fn sell(c: &mut Connection, lines: &[CartLine], rnc: Option<&str>, at: Option<&str>) -> String {
        let t = cart::totals(lines, None, 0);
        let prev_fixed = ids::fixed_ms();
        if let Some(iso) = at { ids::set_now_ms(chrono::DateTime::parse_from_rfc3339(iso).unwrap().timestamp_millis()); }
        let key = ids::uuid_v7(); let name = rnc.map(|r| format!("Cliente {r}"));
        let id = repos::checkout(c, &CheckoutRequest { idempotency_key: &key, totals: &t, payments: &[PaymentIn::new("CASH", t.total_minor())], buyer_rnc: rnc, buyer_name: name.as_deref(), note: None }).unwrap();
        if at.is_some() { ids::set_now_ms(prev_fixed); }
        id
    }
    fn state(c: &Connection, id: &str, st: &str) { c.execute("UPDATE e_cf_queue SET state=? WHERE sale_id=?", [st, id]).unwrap(); }

    #[test] fn summary_equals_sum_of_lines_and_invoices_exactly() {
        let mut c = db::open_memory().unwrap(); let mut r = StdRng::seed_from_u64(11);
        for i in 0..60 {
            let n = r.random_range(1..6);
            let ls: Vec<CartLine> = (0..n).map(|j| {
                let qty = if r.random_bool(0.5) { r.random_range(1..5) * 1000 } else { r.random_range(1..3000) };
                let price = r.random_range(1..90_000); let tc = TaxClass::ALL[r.random_range(0..3)]; let inc = r.random_bool(0.5);
                let d = if r.random_range(0..4) == 0 { Some(Discount::Percent(r.random_range(1..3000))) } else { None };
                line(&c, &format!("l{j}"), qty, price, tc, inc, d)
            }).collect();
            sell(&mut c, &ls, if i % 5 == 0 { Some("131234567") } else { None }, None);
        }
        let idv: Vec<String> = query(&c, "SELECT id FROM sales", []).unwrap().iter().map(|r| r.s("id")).collect();
        for (i, id) in idv.iter().take(4).enumerate() { sales::refund(&mut c, id, "CASH", &format!("r{i}")).unwrap(); }
        let s = summary(&c, &all()).unwrap();
        let sl = one(&c, "SELECT SUM(CASE WHEN s.kind='SALE' THEN l.net_minor+l.itbis_minor END) sold, SUM(CASE WHEN s.kind<>'SALE' THEN l.net_minor+l.itbis_minor END) cn,
            SUM(CASE WHEN s.kind='SALE' THEN l.itbis_minor END) it FROM sales s JOIN sale_lines l ON l.sale_id=s.id", []).unwrap().unwrap();
        assert_eq!(sl.l("sold"), s.sold_minor); assert_eq!(-sl.l("cn"), s.credit_notes_minor); assert_eq!(sl.l("it"), s.itbis_minor());
        assert_eq!(scalar(&c, "SELECT SUM(total_minor) FROM sales WHERE kind='SALE'", []).unwrap(), s.sold_minor);
        assert_eq!(-scalar(&c, "SELECT SUM(total_minor) FROM sales WHERE kind<>'SALE'", []).unwrap(), s.credit_notes_minor);
        assert_eq!(scalar(&c, "SELECT SUM(itbis_minor) FROM sales WHERE kind='SALE'", []).unwrap(), s.itbis_minor());
        assert_eq!(s.sold_minor, s.taxed18_minor + s.itbis18_minor + s.taxed16_minor + s.itbis16_minor + s.exempt_minor);
        assert_eq!(64, s.count); assert_eq!(4, s.credit_notes_count);
        let ex = export_rows(&c, &all()).unwrap();
        assert_eq!(64, ex.len());
        for e in &ex { assert_eq!(e.l("total"), e.l("t18") + e.l("i18") + e.l("t16") + e.l("i16") + e.l("ex")); }
        assert_eq!(s.sold_minor - s.credit_notes_minor, ex.iter().map(|e| e.l("total")).sum::<i64>());
        assert_eq!(4, ex.iter().filter(|e| e.s("kind") == "REFUND" && e.l("ecf_type") == 34).count());
    }
    #[test] fn status_buckets_counts_and_filter() {
        let mut c = db::open_memory().unwrap();
        let a: Vec<String> = (0..6).map(|_| { let l = line(&c, "c", 1000, 5000, TaxClass::ItbisStandard, true, None); sell(&mut c, &[l], None, None) }).collect();
        state(&c, &a[0], "ACCEPTED"); state(&c, &a[1], "ACCEPTED_CONDITIONAL"); state(&c, &a[2], "FAILED_RETRYABLE"); state(&c, &a[3], "REJECTED"); state(&c, &a[4], "SUBMITTED");
        let m = status_counts(&c, &all()).unwrap();
        assert_eq!(2, m[&Some(InvStatus::Accepted)]); assert_eq!(2, m[&Some(InvStatus::Pending)]); assert_eq!(1, m[&Some(InvStatus::Rejected)]); assert_eq!(1, m[&Some(InvStatus::NotSetup)]); assert_eq!(6, m[&None]);
        for st in InvStatus::ALL {
            assert_eq!(m[&Some(st)] as usize, page(&c, &all().status(Some(st)), 60, 0).unwrap().len());
            assert_eq!(m[&Some(st)], summary(&c, &all().status(Some(st))).unwrap().count);
        }
        assert_eq!(m, status_counts(&c, &all().status(Some(InvStatus::Accepted))).unwrap());
        assert!(page(&c, &all().status(Some(InvStatus::Pending)), 60, 0).unwrap().iter().all(|r| r.status() == InvStatus::Pending));
    }
    #[test] fn date_type_and_search_filters() {
        let mut c = db::open_memory().unwrap();
        let l1 = line(&c, "a", 2000, 5000, TaxClass::ItbisStandard, true, None); let d1 = sell(&mut c, &[l1], None, Some("2026-10-01T15:00:00.000Z"));
        let l2 = line(&c, "b", 1000, 7500, TaxClass::ItbisExempt, true, None); let d2 = sell(&mut c, &[l2], Some("130000001"), Some("2026-10-30T15:00:00.000Z"));
        let l3 = line(&c, "c", 1000, 1234, TaxClass::ItbisReduced, true, None); let d3 = sell(&mut c, &[l3], None, Some("2026-09-15T15:00:00.000Z"));
        let (f, t) = range::days(NaiveDate::from_ymd_opt(2026, 10, 1).unwrap(), NaiveDate::from_ymd_opt(2026, 10, 31).unwrap(), &NY);
        let got: BTreeSet<String> = page(&c, &InvFilter::new(&f, &t), 60, 0).unwrap().into_iter().map(|r| r.sale_id).collect();
        assert_eq!(BTreeSet::from([d1.clone(), d2.clone()]), got);
        let (lf, lt) = range::days(NaiveDate::from_ymd_opt(2026, 9, 1).unwrap(), NaiveDate::from_ymd_opt(2026, 9, 30).unwrap(), &NY);
        assert_eq!(vec![d3.clone()], page(&c, &InvFilter::new(&lf, &lt), 60, 0).unwrap().into_iter().map(|r| r.sale_id).collect::<Vec<_>>());
        let type2 = scalar(&c, "SELECT ecf_type FROM sales WHERE id=?", [&d2]).unwrap();
        assert_eq!(vec![d2.clone()], page(&c, &all().types(&[type2]), 60, 0).unwrap().into_iter().map(|r| r.sale_id).filter(|x| *x == d2).collect::<Vec<_>>());
        assert!(page(&c, &all().types(&[34]), 60, 0).unwrap().is_empty());
        let ids_of = |s: &str| page(&c, &all().search(s), 60, 0).unwrap().into_iter().map(|r| r.sale_id).collect::<Vec<_>>();
        assert_eq!(vec![d2.clone()], ids_of("130000001")); assert_eq!(vec![d1], ids_of("100.00")); assert_eq!(vec![d3], ids_of("12.34"));
    }
    #[test] fn pages_are_stable_and_complete() {
        let mut c = db::open_memory().unwrap();
        for i in 0..130 { let l = line(&c, "x", 1000, 100 + i, TaxClass::ItbisStandard, true, None); sell(&mut c, &[l], None, Some(&format!("2026-10-{:02}T12:00:00.000Z", 1 + i % 28))); }
        let mut seen = vec![]; let mut off = 0;
        loop { let p = page(&c, &all(), 50, off).unwrap(); if p.is_empty() { break; } seen.extend(p); off += 50; }
        assert_eq!(130, seen.len()); assert_eq!(130, seen.iter().map(|r| r.sale_id.clone()).collect::<BTreeSet<_>>().len());
        let mut sorted: Vec<String> = seen.iter().map(|r| r.created_at.clone()).collect(); sorted.sort_by(|a, b| b.cmp(a));
        assert_eq!(sorted, seen.iter().map(|r| r.created_at.clone()).collect::<Vec<_>>());
    }
    #[test] fn queries_use_indexes() {
        let c = db::open_memory().unwrap();
        let plan = query(&c, "EXPLAIN QUERY PLAN SELECT s.id FROM sales s LEFT JOIN e_cf_queue q ON q.sale_id = s.id WHERE s.created_at >= ? AND s.created_at < ? ORDER BY s.created_at DESC LIMIT 60", ["a", "b"])
            .unwrap().iter().map(|r| r.s("detail")).collect::<Vec<_>>().join(", ");
        assert!(plan.contains("ix_sales_created") || plan.contains("ix_sales_type_created"), "{plan}"); assert!(!plan.contains("SCAN q"), "{plan}");
        let p2 = query(&c, "EXPLAIN QUERY PLAN SELECT * FROM sale_lines WHERE sale_id=?", ["x"]).unwrap().iter().map(|r| r.s("detail")).collect::<Vec<_>>().join(", ");
        assert!(p2.contains("INDEX"), "{p2}");
    }
    #[test] fn ranges_cover_local_days() {
        let d = NaiveDate::from_ymd_opt(2026, 10, 30).unwrap();
        assert_eq!(("2026-10-30T04:00:00.000Z".to_string(), "2026-10-31T04:00:00.000Z".to_string()), range::days(d, d, &NY));
        let sys = chrono::Local;
        let want = crate::data::cash::day_start_utc(NaiveDate::from_ymd_opt(2026, 9, 1).unwrap(), &sys);
        assert_eq!(&want[..16], &range::last_month(d, &sys).0[..16]);
        assert!("2026-10-30T04:00:00Z" >= "2026-10-30T04:00:00.000Z"); assert!("2026-10-30T03:59:59.999Z" < "2026-10-30T04:00:00.000Z");
    }
}
