//! Display helpers shared by screens, prints and exports: `localTime`, `CuadreFmt` (CuadreScreen.kt), `statSections` (OpsScreens.kt).
use crate::core::money;
use crate::data::cash::{self, Refund, View};
use crate::data::invoices::InvStatus;
use crate::data::reports::MonthStats;
use crate::i18n::fmt;
use chrono::{DateTime, Datelike, TimeZone, Timelike};
use chrono_tz::America::Santo_Domingo;
use chrono_tz::Tz;

/// Dominican Republic time (UTC-4, no DST). Every sale date shown on screen uses this, not raw UTC and not the computer's zone.
pub const DR: Tz = Santo_Domingo;

pub type Tr<'a> = &'a dyn Fn(&str) -> String;

fn parse<Z: TimeZone>(iso: &str, z: &Z) -> Option<DateTime<Z>> { DateTime::parse_from_rfc3339(iso).ok().map(|d| d.with_timezone(z)) }
/// "dd/MM/yy HH:mm" in America/Santo_Domingo (falls back to the raw text).
pub fn local_time(iso: &str) -> String { parse(iso, &DR).map(|d| d.format("%d/%m/%y %H:%M").to_string()).unwrap_or_else(|| iso.into()) }
/// Receipt issued line: "dd-MM-yyyy HH:mm" in America/Santo_Domingo (ReceiptScreen.kt / DrTime.receipt).
pub fn receipt_time(iso: &str) -> String { parse(iso, &DR).map(|d| d.format("%d-%m-%Y %H:%M").to_string()).unwrap_or_else(|| iso.into()) }
pub fn rd(m: i64) -> String { format!("{}{}", if m < 0 { "-" } else { "" }, money::format_rd(m.abs())) }

const DAYS_ES: [&str; 7] = ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"];
const DAYS_EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MON_ES: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"];
const MON_EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
pub const MONTHS_ES: [&str; 12] = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"];
pub const MONTHS_EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
pub const WEEKDAYS_ES: [&str; 7] = ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"];
pub const WEEKDAYS_EN: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/// "8:15 a. m." (es-DO) / "8:15 AM".
pub fn time_in<Z: TimeZone>(iso: &str, lang: &str, z: &Z) -> String {
    let Some(d) = parse(iso, z) else { return iso.into() };
    let (pm, h) = d.hour12();
    let ap = if lang == "en" { if pm { "PM" } else { "AM" } } else if pm { "p. m." } else { "a. m." };
    format!("{h}:{:02} {ap}", d.minute())
}
pub fn time(iso: &str, lang: &str) -> String { time_in(iso, lang, &DR) }
/// "lun 9 de nov" / "Mon Nov 9".
pub fn day_in<Z: TimeZone>(iso: &str, lang: &str, z: &Z) -> String {
    let Some(d) = parse(iso, z) else { return iso.into() };
    let wd = d.weekday().num_days_from_monday() as usize; let m = d.month0() as usize;
    if lang == "en" { format!("{} {} {}", DAYS_EN[wd], MON_EN[m], d.day()) } else { format!("{} {} de {}", DAYS_ES[wd], d.day(), MON_ES[m]) }
}
pub fn day(iso: &str, lang: &str) -> String { day_in(iso, lang, &DR) }
pub fn month_short(m0: usize, lang: &str) -> String { (if lang == "en" { MON_EN } else { MON_ES })[m0 % 12].to_string() }
pub fn weekday_short(wd: usize, lang: &str) -> String { (if lang == "en" { DAYS_EN } else { DAYS_ES })[wd % 7].to_string() }

pub fn items(r: &Refund) -> String { r.lines.iter().map(|l| format!("{} × {}", l.description, money::format_qty(l.qty_milli))).collect::<Vec<_>>().join(", ") }
pub fn paid_back(r: &Refund, t: Tr) -> String {
    r.payments.iter().filter(|(_, v)| **v != 0).map(|(k, v)| fmt(&t("cq_back_amount"), &[&money::format_rd(*v), &t(&format!("cq_by_{k}"))])).collect::<Vec<_>>().join(" + ")
}
pub fn result_text(diff: i64, t: Tr) -> String {
    match cash::result(diff) {
        cash::CuadreResult::Exact => t("cq_exact"),
        cash::CuadreResult::Over => fmt(&t("cq_over"), &[&money::format_rd(diff)]),
        cash::CuadreResult::Short => fmt(&t("cq_short"), &[&money::format_rd(-diff)]),
    }
}
pub const METHODS: [&str; 4] = ["CASH", "CARD", "TRANSFER", "STORE_CREDIT"];

/// The small summary that is printed or shared: label/value pairs (CuadreFmt.summary).
pub fn summary_in<Z: TimeZone>(v: &View, t: Tr, lang: &str, z: &Z) -> Vec<(String, String)> {
    let r = money::format_rd;
    // Same rule as Reportes: "Ventas" without propina, propina apart, then the total collected with propina (split by method).
    let mut o = vec![(t("cq_step1"), r(v.drawer.opening)), (t("cq_step2"), r(v.sales_no_tip()))];
    if v.tip != 0 || v.sales_tip != 0 {
        o.push((t("cq_tip"), r(v.tip))); o.push((format!("  {}", t("cq_tip_cash_short")), r(v.tip_cash)));
        o.push((t("cq_total_with_tip"), r(v.sales_total)));
    }
    for m in METHODS { if let Some(a) = v.by_method.get(m).filter(|a| **a != 0) { o.push((format!("  {}", t(&format!("pay_{m}"))), r(*a))); } }
    if !v.refunds.is_empty() {
        o.push((fmt(&t("cq_refunds_n"), &[&v.refunds.len().to_string()]), format!("-{}", r(v.refunds_total()))));
        let mut rs: Vec<&Refund> = v.refunds.iter().collect(); rs.sort_by(|a, b| a.at.cmp(&b.at));
        for x in rs {
            o.push((format!("  {} {}", time_in(&x.at, lang, z), items(x)), format!("-{}", r(x.amount()))));
            for (m, a) in x.payments.iter().filter(|(_, a)| **a != 0) { o.push((format!("    {}", t(&format!("pay_{m}"))), format!("-{}", r(*a)))); }
        }
        o.push((t("cq_net"), r(v.net_total())));
    }
    if v.drawer.cash_refunds != 0 { o.push((t("cq_cash_refunds"), format!("-{}", r(v.drawer.cash_refunds)))); }
    if v.drawer.other != 0 { o.push((t("cq_other"), r(v.drawer.other))); }
    o.push((t("cq_should_have"), r(v.closed.as_ref().map(|c| c.expected).unwrap_or(v.drawer.expected()))));
    if v.tip_cash != 0 { o.push((format!("  {}", t("cq_tip_in_drawer")), r(v.tip_cash))); }
    if let Some(c) = &v.closed { o.push((t("cq_counted"), r(c.counted))); o.push((t("cq_result"), result_text(c.difference(), t))); }
    o
}
pub fn summary(v: &View, t: Tr, lang: &str) -> Vec<(String, String)> { summary_in(v, t, lang, &DR) }
pub fn share_text(v: &View, t: Tr, business: Option<&str>, date_label: &str, lang: &str) -> String {
    let mut l: Vec<String> = business.map(|b| vec![b.to_string()]).unwrap_or_default();
    l.push(format!("{} · {date_label}", t("cq_title"))); l.push(String::new());
    l.extend(summary(v, t, lang).into_iter().map(|(a, b)| format!("{a}: {b}")));
    l.join("\n")
}

/// statSections (OpsScreens.kt): what the report PDF / Excel "Resumen" contains.
pub fn stat_sections(t: Tr, s: &MonthStats) -> Vec<(String, Vec<(String, String)>)> {
    let r = money::format_rd;
    let mut sum = vec![(t("gross_sales"), r(s.gross_minor)), (t("discounts"), r(s.discount_minor)), (t("refunds"), r(s.refunds_minor)), (t("net_sales"), r(s.net_minor)),
        ("ITBIS".to_string(), r(s.itbis_minor)), (t("tickets"), s.tickets.to_string()), (t("avg_ticket"), r(s.avg_ticket_minor))];
    if let Some(c) = s.cogs_minor { sum.push((t("cogs"), r(c))); }
    vec![(t("summary"), sum),
        (t("payment_mix"), s.payment_mix.iter().map(|(k, v)| (t(&format!("pay_{k}")), r(*v))).collect()),
        (t("top_items"), s.top_items.iter().map(|(d, q, n)| (format!("{d} × {}", money::format_qty(*q)), r(*n))).collect())]
}

pub fn status_key(s: Option<InvStatus>) -> &'static str {
    match s { None => "inv_all", Some(InvStatus::Accepted) => "inv_accepted", Some(InvStatus::Pending) => "inv_pending", Some(InvStatus::Rejected) => "inv_rejected",
        Some(InvStatus::NotSetup) => "inv_not_setup", Some(InvStatus::Voided) => "inv_voided" }
}
pub fn pill_key(s: InvStatus) -> String { format!("inv_s_{}", s.key().to_lowercase()) }
pub fn type_key(t: i64) -> &'static str { match t { 31 => "inv_t31", 32 => "inv_t32", 34 => "inv_t34", _ => "inv_tother" } }
pub fn hour_label(h: usize) -> String { match h { 0 => "12a".into(), h if h < 12 => format!("{h}a"), 12 => "12p".into(), h => format!("{}p", h - 12) } }

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::America::Santo_Domingo as Z;
    #[test] fn times_and_days_like_android() {
        let iso = "2026-11-09T12:15:00Z"; // 8:15 local
        assert_eq!("8:15 a. m.", time_in(iso, "es", &Z)); assert_eq!("8:15 AM", time_in(iso, "en", &Z));
        assert_eq!("4:05 p. m.", time_in("2026-11-09T20:05:00Z", "es", &Z));
        assert_eq!("lun 9 de nov", day_in(iso, "es", &Z)); assert_eq!("Mon Nov 9", day_in(iso, "en", &Z));
        assert_eq!(vec!["12a", "1a", "12p", "11p"], [0, 1, 12, 23].iter().map(|h| hour_label(*h)).collect::<Vec<_>>());
        assert_eq!("-RD$5.00", rd(-500));
        // 16:30 UTC is 12:30 in America/Santo_Domingo (UTC-4, no DST). Never the raw ISO stamp.
        assert_eq!("20/11/26 12:30", local_time("2026-11-20T16:30:00Z"));
        assert_eq!("20-11-2026 12:30", receipt_time("2026-11-20T16:30:00Z"));
        assert_eq!("01/01/26 00:00", local_time("2026-01-01T04:00:00Z"));
        assert!(!local_time("2026-11-20T16:30:00Z").contains("T16:30"));
        assert_eq!(local_time("2026-11-20T16:30:00Z"), local_time("2026-11-20T16:30:00Z")); // stable, not computer-local
    }
}
