//! Receipt / Representación Impresa, port of `print/Receipt.kt` + `ReceiptLoader`. Pure, unit-testable.
use super::escpos::{Block, EscPos};
use crate::core::money;
use crate::data::repos;
use anyhow::{anyhow, Result};
use rusqlite::Connection;

#[derive(Clone, Debug, PartialEq)]
pub struct ReceiptLine { pub qty: String, pub desc: String, pub amount: i64 }

#[derive(Clone, Debug, PartialEq)]
pub struct ReceiptData {
    pub biz_name: String, pub rnc: Option<String>, pub address: Option<String>, pub phone: Option<String>,
    pub kind: String, pub ecf_type: i64, pub encf: Option<String>, pub issued_at: String,
    pub buyer_rnc: Option<String>, pub buyer_name: Option<String>,
    pub lines: Vec<ReceiptLine>, pub subtotal: i64, pub discount: i64, pub itbis: i64, pub total: i64,
    pub payments: Vec<(String, i64)>, pub change: i64,
    pub qr_url: Option<String>, pub security_code: Option<String>, pub signed_at: Option<String>, pub ecf_state: Option<String>, pub contingency: bool,
    pub footer: Option<String>,
    /// Propina legal 10% (0 = not charged). `total` already includes it.
    pub tip: i64,
    /// ITBIS rate of the sale (1800 / 1600) when all taxed lines share one rate; shown as "ITBIS 18%" / "ITBIS 16%".
    pub itbis_bp: Option<i64>,
    /// ITBIS broken out by rate (0 if that rate is not in the sale).
    pub itbis_std: i64,
    pub itbis_red: i64,
}

/// Type names per DGII nomenclature.
pub fn type_name(t: i64, es: bool) -> String {
    match t {
        31 => if es { "Factura de Crédito Fiscal Electrónica" } else { "Electronic Tax Credit Invoice" }.into(),
        32 => if es { "Factura de Consumo Electrónica" } else { "Electronic Consumer Invoice" }.into(),
        34 => if es { "Nota de Crédito Electrónica" } else { "Electronic Credit Note" }.into(),
        _ => format!("e-CF {t}"),
    }
}

/// Exact DGII contingency legend (printed in Spanish regardless of UI language).
pub const CONTINGENCY_LEGEND: &str = "e-CF emitido en modalidad de Contingencia, el cual podrá ser consultado para su validez fiscal, a partir de las setenta y dos (72) horas.";

pub fn blocks(d: &ReceiptData, cols: usize, es: bool) -> Vec<Block> {
    let mut o = vec![Block::Text { text: d.biz_name.clone(), align: 1, bold: true, big: cols >= 48 }];
    if let Some(r) = &d.rnc { o.push(Block::center(format!("RNC: {r}"))); }
    if let Some(a) = &d.address { o.push(Block::center(a.clone())); }
    if let Some(p) = &d.phone { o.push(Block::center(format!("Tel: {p}"))); }
    o.push(Block::Rule);
    let pending = d.encf.is_none();
    if pending {
        o.push(Block::center_bold(if es { "COMPROBANTE PROVISIONAL" } else { "PROVISIONAL RECEIPT" }));
        o.push(Block::center(if es { "Facturación electrónica pendiente. Su e-CF se emitirá luego." } else { "Electronic invoicing pending. Your e-CF will be issued later." }));
    } else {
        o.push(Block::center_bold(type_name(d.ecf_type, es)));
        o.push(Block::center_bold(format!("e-NCF: {}", d.encf.as_deref().unwrap_or(""))));
    }
    o.push(Block::text(format!("{}{}", if es { "Fecha: " } else { "Date: " }, d.issued_at)));
    if let Some(r) = d.buyer_rnc.as_ref().filter(|s| !s.trim().is_empty()) { o.push(Block::text(format!("{}{r}", if es { "RNC Comprador: " } else { "Buyer RNC: " }))); }
    if let Some(n) = d.buyer_name.as_ref().filter(|s| !s.trim().is_empty()) { o.push(Block::text(format!("{}{n}", if es { "Razón social: " } else { "Buyer: " }))); }
    o.push(Block::Rule);
    // Order (as on the sales screen): line prices sin ITBIS, [Descuento], Subtotal sin ITBIS, ITBIS, Propina, TOTAL — each line adds up to the next.
    for l in &d.lines { o.push(Block::pair(format!("{} {}", l.qty, l.desc), money::format(l.amount))); }
    o.push(Block::Rule);
    if d.discount != 0 { o.push(Block::pair(if es { "Descuento" } else { "Discount" }, format!("-{}", money::format(d.discount)))); }
    o.push(Block::pair(if es { "Subtotal sin ITBIS" } else { "Subtotal before ITBIS" }, money::format(d.subtotal - d.discount)));
    match (d.itbis_std > 0, d.itbis_red > 0) {
        (true, true) => { o.push(Block::pair("ITBIS 18%", money::format(d.itbis_std))); o.push(Block::pair("ITBIS 16%", money::format(d.itbis_red))); }
        (true, false) => o.push(Block::pair("ITBIS 18%", money::format(d.itbis_std))),
        (false, true) => o.push(Block::pair("ITBIS 16%", money::format(d.itbis_red))),
        (false, false) => o.push(Block::pair(match d.itbis_bp { Some(bp) if bp > 0 => format!("ITBIS {}%", bp / 100), _ => "ITBIS".into() }, money::format(d.itbis))),
    }
    if d.tip != 0 { o.push(Block::pair(if es { "Propina legal 10%" } else { "Service charge 10%" }, money::format(d.tip))); }
    o.push(Block::Pair2 { left: "TOTAL".into(), right: format!("RD${}", money::format(d.total)), bold: true });
    for (m, a) in &d.payments { o.push(Block::pair(m.clone(), money::format(*a))); }
    if d.change > 0 { o.push(Block::pair(if es { "Cambio" } else { "Change" }, money::format(d.change))); }
    if !pending {
        o.push(Block::Rule);
        if let Some(q) = &d.qr_url { o.push(Block::Qr { data: q.clone(), module: if cols >= 48 { 6 } else { 4 } }); }
        if let Some(s) = &d.security_code { o.push(Block::center(format!("{}{s}", if es { "Código de seguridad: " } else { "Security code: " }))); }
        if let Some(s) = &d.signed_at { o.push(Block::center(format!("{}{s}", if es { "Fecha de firma: " } else { "Signed: " }))); }
        if d.contingency { o.push(Block::center(CONTINGENCY_LEGEND)); }
        if d.ecf_state.as_deref() == Some("SIMULATED") { o.push(Block::center_bold("*** SIMULADO - SIN VALIDEZ FISCAL ***")); }
    }
    if let Some(f) = &d.footer { o.push(Block::center(f.clone())); }
    o.push(Block::center(if es { "¡Gracias por su compra!" } else { "Thank you!" }));
    o.push(Block::Cut);
    o
}

/// Plain-text preview for the screen / share (same layout as Android).
pub fn preview(blocks: &[Block], cols: usize) -> String {
    let e = EscPos::new(if cols >= 48 { 80 } else { 58 });
    let mut s = String::new();
    for b in blocks {
        match b {
            Block::Text { text, align, .. } => for l in e.wrap(text) {
                if *align == 1 { let n = l.chars().count(); s.push_str(&format!("{}{l}\n", " ".repeat((cols + n) / 2 - n))); } else { s.push_str(&l); s.push('\n'); }
            },
            Block::Pair2 { left, right, .. } => { s.push_str(&e.pair(left, right)); s.push('\n'); }
            Block::Rule => { s.push_str(&"-".repeat(cols)); s.push('\n'); }
            Block::Qr { .. } => { s.push_str(&format!("{}[QR]\n", " ".repeat((cols + 4) / 2 - 4))); }
            _ => {}
        }
    }
    s
}

/// Build the receipt for a saved sale from the DB (port of ReceiptLoader.load). `t` translates payment method keys.
pub fn load(c: &Connection, sale_id: &str, es: bool, t: &dyn Fn(&str) -> String) -> Result<ReceiptData> {
    let s = repos::sale(c, sale_id)?.ok_or_else(|| anyhow!("sale not found"))?;
    let q = repos::queue_row(c, sale_id)?;
    let b = repos::business(c);
    let pays = repos::payments(c, sale_id)?;
    // old simulated documents keep saying SIMULADO; nothing new can be simulated (0.9.22)
    let sim = c.query_row("SELECT track_id FROM e_cf_queue WHERE sale_id=?", [sale_id], |r| r.get::<_, Option<String>>(0)).ok().flatten().is_some_and(|t| t.starts_with("SIM-"));
    let issued = crate::fmt::receipt_time(&s.created_at);
    let _ = es;
    let lines = repos::sale_lines(c, sale_id)?;
    let mut rates: Vec<i64> = lines.iter().filter(|l| l.itbis != 0).map(|l| l.tax_rate_bp).collect(); rates.sort(); rates.dedup();
    let rate = if rates.len() == 1 { Some(rates[0]) } else { None };
    let itbis_std = lines.iter().filter(|l| l.tax_class == "ITBIS_STANDARD").map(|l| l.itbis).sum();
    let itbis_red = lines.iter().filter(|l| l.tax_class == "ITBIS_REDUCED").map(|l| l.itbis).sum();
    Ok(ReceiptData {
        biz_name: b.as_ref().and_then(|b| b.trade_name.clone().or(Some(b.legal_name.clone()))).or_else(|| repos::setting(c, "biz.display")).unwrap_or_else(|| "CajitaRD".into()),
        rnc: b.as_ref().map(|b| b.rnc.clone()), address: b.as_ref().and_then(|b| b.address.clone()), phone: b.as_ref().and_then(|b| b.phone.clone()),
        kind: s.kind.clone(), ecf_type: s.ecf_type, encf: q.as_ref().and_then(|q| q.encf.clone()), issued_at: issued,
        buyer_rnc: s.buyer_rnc.clone(), buyer_name: s.buyer_name.clone(),
        lines: lines.into_iter().map(|l| ReceiptLine { qty: money::format_qty(l.qty_milli), desc: l.description, amount: l.gross }).collect(),
        subtotal: s.subtotal, discount: s.discount, itbis: s.itbis, total: s.total + s.tip,
        payments: pays.iter().map(|p| (t(&p.method), p.amount)).collect(), change: pays.iter().filter_map(|p| p.change).sum(),
        qr_url: q.as_ref().and_then(|q| q.qr_url.clone()), security_code: q.as_ref().and_then(|q| q.security_code.clone()), signed_at: q.as_ref().and_then(|q| q.signed_at.clone()),
        ecf_state: if sim { Some("SIMULATED".into()) } else { q.as_ref().map(|q| q.state.clone()) }, contingency: q.as_ref().is_some_and(|q| q.contingency),
        footer: repos::setting(c, "receipt.footer"), tip: s.tip, itbis_bp: rate, itbis_std, itbis_red,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn data() -> ReceiptData {
        ReceiptData { biz_name: "Mala Noche No!".into(), rnc: Some("101000001".into()), address: None, phone: None, kind: "SALE".into(), ecf_type: 32, encf: None,
            issued_at: "10-11-2026 21:00".into(), buyer_rnc: None, buyer_name: None, lines: vec![ReceiptLine { qty: "1".into(), desc: "GP Honey".into(), amount: 30000 }],
            subtotal: 30000, discount: 0, itbis: 5400, total: 38400, payments: vec![("Efectivo".into(), 38400)], change: 0, qr_url: None, security_code: None,
            signed_at: None, ecf_state: None, contingency: false, footer: None, tip: 3000, itbis_bp: None, itbis_std: 0, itbis_red: 0 }
    }
    /// PropinaTest.receipt_shows_propina_line (same strings as Android).
    #[test] fn receipt_shows_propina_line() {
        let txt = preview(&blocks(&data(), 32, true), 32);
        assert!(txt.contains("Propina legal 10%"), "{txt}"); assert!(txt.contains("30.00")); assert!(txt.contains("RD$384.00"));
        assert!(txt.contains("300.00"), "{txt}");
        assert!(!txt.contains("354.00"), "{txt}");
        let mut none = data(); none.tip = 0; none.total = 35400;
        assert!(!preview(&blocks(&none, 32, true), 32).contains("Propina"));
    }
    /// PropinaTest.receipt_lines_are_net_then_subtotal_itbis_tip_total
    #[test] fn receipt_lines_are_net_then_subtotal_itbis_tip_total() {
        let d = ReceiptData { lines: vec![
            ReceiptLine { qty: "1".into(), desc: "Electric Margarita".into(), amount: 30000 },
            ReceiptLine { qty: "1".into(), desc: "Piña Colada virgen".into(), amount: 25000 },
        ], subtotal: 55000, itbis: 9900, tip: 5500, total: 70400, payments: vec![("Efectivo".into(), 70400)], ..data() };
        let txt = preview(&blocks(&d, 32, true), 32);
        let pos = |s: &str| txt.find(s).unwrap_or_else(|| panic!("missing {s} in {txt}"));
        assert!(pos("Electric Margarita") < pos("Piña Colada virgen"));
        assert!(pos("300.00") < pos("250.00"));
        assert!(pos("250.00") < pos("Subtotal sin ITBIS"));
        assert!(pos("Subtotal sin ITBIS") < pos("ITBIS"));
        assert!(pos("ITBIS") < pos("Propina legal 10%"));
        assert!(pos("Propina legal 10%") < pos("TOTAL"));
        assert!(pos("TOTAL") < pos("Efectivo"));
        assert!(txt.contains("550.00"));
        assert!(txt.contains("99.00"));
        assert!(txt.contains("55.00"));
        assert!(txt.contains("RD$704.00"));
        assert!(!txt.contains("354.00"), "{txt}");
        assert!(!txt.contains("295.00"), "{txt}");
    }
    #[test] fn provisional_when_no_encf_and_lines_fit_paper() {
        let txt = preview(&blocks(&data(), 32, true), 32);
        assert!(txt.contains("COMPROBANTE PROVISIONAL"));
        for l in txt.lines() { assert!(l.chars().count() <= 32, "{l}"); }
        let en = preview(&blocks(&data(), 48, false), 48);
        assert!(en.contains("PROVISIONAL RECEIPT")); assert!(en.contains("Service charge 10%"));
    }


    #[test] fn mixed_sale_breaks_out_itbis_18_and_16() {
        let d = ReceiptData { lines: vec![
            ReceiptLine { qty: "1".into(), desc: "Café".into(), amount: 5000 },
            ReceiptLine { qty: "1".into(), desc: "Arroz".into(), amount: 4500 },
            ReceiptLine { qty: "1".into(), desc: "Agua".into(), amount: 2000 },
        ], subtotal: 11500, itbis: 1620, total: 13120, payments: vec![("Efectivo".into(), 13120)], itbis_std: 900, itbis_red: 720, ..data() };
        let txt = preview(&blocks(&d, 32, true), 32);
        assert!(txt.contains("ITBIS 18%"), "{txt}");
        assert!(txt.contains("ITBIS 16%"), "{txt}");
        assert!(txt.contains("9.00") && txt.contains("7.20"), "{txt}");
        assert!(txt.contains("131.20"), "{txt}");
        let pos = |s: &str| txt.find(s).unwrap_or_else(|| panic!("missing {s} in {txt}"));
        assert!(pos("Subtotal sin ITBIS") < pos("ITBIS 18%"));
        assert!(pos("ITBIS 18%") < pos("ITBIS 16%"));
        assert!(pos("ITBIS 16%") < pos("TOTAL"));
    }
}
