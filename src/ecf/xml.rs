//! e-CF XML builder, ported 1:1 from `ecf/EcfXml.kt`. Checked against the OFFICIAL DGII XSDs (e-CF 31/32/33/34 v1.0, RFCE 32 v1.0)
//! by the xsd tests. Element order follows the XSD <xs:sequence>. FechaHoraFirma (dd-MM-yyyy HH:mm:ss, GMT-4) is the last element
//! before <Signature>. Our line prices/amounts are tax-EXCLUSIVE, so IndicadorMontoGravado is omitted (= 0, montos sin ITBIS).
use crate::core::money;
use anyhow::{bail, ensure, Result};

#[derive(Clone, Debug, Default)]
pub struct EcfParty { pub rnc: Option<String>, pub name: Option<String>, pub address: Option<String> }
#[derive(Clone, Debug)]
pub struct EcfLine {
    pub no: i64, pub name: String, pub is_service: bool, pub qty_milli: i64, pub unit: String, pub unit_price_minor: i64,
    pub discount_minor: i64, pub amount_minor: i64, pub billing_indicator: i64,
    /// Line pays propina legal → TablaImpuestoAdicional/ImpuestoAdicional/TipoImpuesto 001.
    pub propina: bool,
}
#[derive(Clone, Debug)]
pub struct EcfRef { pub encf_modified: String, pub date_modified: String, pub modification_code: i64 }
#[derive(Clone, Debug)]
pub struct EcfDoc {
    pub typ: i64, pub encf: String, pub seq_expiry: Option<String>, pub issue_date: String, // dd-MM-yyyy
    pub emisor: EcfParty, pub comprador: Option<EcfParty>, pub lines: Vec<EcfLine>,
    pub taxed_std_minor: i64, pub taxed_red_minor: i64, pub exempt_minor: i64, pub itbis_std_minor: i64, pub itbis_red_minor: i64, pub total_minor: i64,
    /// TipoPago: 1 contado, 2 crédito, 3 gratuito (VERIFIED Formato e-CF)
    pub payment_type: i64, pub reference: Option<EcfRef>,
    /// Propina legal (10%). total_minor already includes it.
    pub tip_minor: i64,
}

/// Propina legal: TipoImpuesto 001 (CodificacionTipoImpuestosType), 10%.
pub mod propina { pub const CODE: &str = "001"; pub const RATE: &str = "10.00"; }

/// IndicadorFacturacion (Formato e-CF B.2; XSD enum 0..4).
pub mod billing { pub const NOT_BILLABLE: i64 = 0; pub const ITBIS1_18: i64 = 1; pub const ITBIS2_16: i64 = 2; pub const ITBIS3_0: i64 = 3; pub const EXEMPT: i64 = 4; }

/// UnidadMedida codes (Formato e-CF Tabla IV).
pub fn unit_code(unit: &str) -> Option<i64> {
    Some(match unit.trim().to_uppercase().as_str() {
        "UND" | "U" => 43, "LB" => 23, "KG" => 21, "GR" | "G" => 17, "L" | "LITRO" => 24, "GAL" | "GL" => 15,
        "OZ" => 61, "ML" => 59, "M" => 26, "CAJ" => 6, "PAQ" => 31, "DOC" => 13, "HOR" => 19, "DIA" => 12, "PAR" => 32, "BOT" => 3, "BOTELLA" => 5,
        _ => return None,
    })
}

/// Tiny deterministic writer that emits C14N-compatible XML (no self-closing tags, escaped text, no extra whitespace).
#[derive(Default)]
pub struct XmlW { sb: String }
impl XmlW {
    pub fn open(&mut self, tag: &str) -> &mut Self { self.sb.push('<'); self.sb.push_str(tag); self.sb.push('>'); self }
    pub fn close(&mut self, tag: &str) -> &mut Self { self.sb.push_str("</"); self.sb.push_str(tag); self.sb.push('>'); self }
    pub fn el(&mut self, tag: &str, v: Option<&str>) -> &mut Self {
        if let Some(v) = v.filter(|v| !v.is_empty()) { self.open(tag); self.sb.push_str(&esc(v)); self.close(tag); }
        self
    }
    pub fn e(&mut self, tag: &str, v: &str) -> &mut Self { self.el(tag, Some(v)) }
    pub fn raw(&mut self, s: &str) -> &mut Self { self.sb.push_str(s); self }
    pub fn done(&self) -> String { self.sb.clone() }
}
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() { match c { '&' => o.push_str("&amp;"), '<' => o.push_str("&lt;"), '>' => o.push_str("&gt;"), '\r' => o.push_str("&#xD;"), _ => o.push(c) } }
    o
}

pub const DECL: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>";

fn parse_dmy(s: &str) -> Option<chrono::NaiveDate> { chrono::NaiveDate::parse_from_str(s, "%d-%m-%Y").ok() }
fn fhf_ok(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 19 || b[2] != b'-' || b[5] != b'-' || b[10] != b' ' || b[13] != b':' || b[16] != b':' { return false; }
    let n = |a: usize, l: usize| s.get(a..a + l).filter(|x| x.bytes().all(|c| c.is_ascii_digit())).and_then(|x| x.parse::<u32>().ok());
    matches!((n(0, 2), n(3, 2), n(6, 4), n(11, 2), n(14, 2), n(17, 2)),
        (Some(d), Some(m), Some(y), Some(h), Some(mi), Some(se)) if (1..=31).contains(&d) && (1..=12).contains(&m) && (1900..=2099).contains(&y) && h < 24 && mi < 60 && se < 60)
}

/// IndicadorNotaCredito (Formato e-CF A.5): 1 if the modified e-CF was issued more than 30 calendar days before.
pub fn credit_note_indicator(issue_date: &str, modified_date: &str) -> i64 {
    match (parse_dmy(modified_date), parse_dmy(issue_date)) { (Some(m), Some(i)) if (i - m).num_days() > 30 => 1, _ => 0 }
}

fn trunc(s: Option<&str>, n: usize) -> Option<String> { s.map(|s| s.trim().chars().take(n).collect::<String>()).filter(|s| !s.is_empty()) }
fn blank(s: &Option<String>) -> bool { s.as_deref().map_or(true, |s| s.trim().is_empty()) }

/// The unsigned document WITHOUT XML declaration (canonical form used for signing).
pub fn build(d: &EcfDoc, fecha_hora_firma: &str) -> Result<String> {
    if ![31, 32, 33, 34].contains(&d.typ) { bail!("unsupported type {}", d.typ); }
    ensure!(fhf_ok(fecha_hora_firma), "FechaHoraFirma must be dd-MM-yyyy HH:mm:ss");
    ensure!(!blank(&d.emisor.address), "DireccionEmisor is required by the DGII XSD (fill in the business address)");
    if d.typ == 31 {
        ensure!(!d.comprador.as_ref().map_or(true, |c| blank(&c.rnc)), "type 31 requires buyer RNC");
        ensure!(!d.comprador.as_ref().map_or(true, |c| blank(&c.name)), "type 31 requires buyer name");
    }
    if d.typ == 34 || d.typ == 33 { ensure!(d.reference.is_some(), "credit/debit note requires reference"); }
    if d.typ == 31 || d.typ == 33 { ensure!(!blank(&d.seq_expiry), "type {} requires FechaVencimientoSecuencia", d.typ); }
    let a = money::xml;
    let mut w = XmlW::default();
    w.open("ECF").open("Encabezado").e("Version", "1.0");
    w.open("IdDoc").e("TipoeCF", &d.typ.to_string()).e("eNCF", &d.encf);
    if d.typ == 31 || d.typ == 33 { w.el("FechaVencimientoSecuencia", d.seq_expiry.as_deref()); }
    if d.typ == 34 { w.e("IndicadorNotaCredito", &credit_note_indicator(&d.issue_date, &d.reference.as_ref().unwrap().date_modified).to_string()); }
    if d.typ != 34 { w.e("TipoIngresos", "01"); } // 01 = Ingresos por operaciones (no financieros)
    w.e("TipoPago", &d.payment_type.to_string()).close("IdDoc");
    w.open("Emisor").el("RNCEmisor", d.emisor.rnc.as_deref()).el("RazonSocialEmisor", trunc(d.emisor.name.as_deref(), 150).as_deref())
        .el("DireccionEmisor", trunc(d.emisor.address.as_deref(), 100).as_deref()).e("FechaEmision", &d.issue_date).close("Emisor");
    let buyer = d.comprador.as_ref().filter(|b| !blank(&b.rnc) || !blank(&b.name));
    // XSD: Comprador is mandatory for 31 and 32 (all children optional in 32), optional for 33/34.
    if buyer.is_some() || d.typ == 31 || d.typ == 32 {
        w.open("Comprador").el("RNCComprador", buyer.and_then(|b| b.rnc.as_deref()).map(str::trim))
            .el("RazonSocialComprador", trunc(buyer.and_then(|b| b.name.as_deref()), 150).as_deref()).close("Comprador");
    }
    w.open("Totales");
    totals(&mut w, d, true);
    w.e("MontoTotal", &a(d.total_minor)).close("Totales").close("Encabezado");
    w.open("DetallesItems");
    for l in &d.lines {
        w.open("Item").e("NumeroLinea", &l.no.to_string()).e("IndicadorFacturacion", &l.billing_indicator.to_string())
            .e("NombreItem", &trunc(Some(&l.name), 80).unwrap_or_else(|| "-".into())).e("IndicadorBienoServicio", if l.is_service { "2" } else { "1" })
            .e("CantidadItem", &money::xml_qty(l.qty_milli)).el("UnidadMedida", unit_code(&l.unit).map(|c| c.to_string()).as_deref())
            .e("PrecioUnitarioItem", &a(l.unit_price_minor));
        if l.discount_minor != 0 { w.e("DescuentoMonto", &a(l.discount_minor)); }
        if l.propina && d.tip_minor > 0 {
            w.open("TablaImpuestoAdicional").open("ImpuestoAdicional").e("TipoImpuesto", propina::CODE).close("ImpuestoAdicional").close("TablaImpuestoAdicional");
        }
        w.e("MontoItem", &a(l.amount_minor)).close("Item");
    }
    w.close("DetallesItems");
    if let Some(r) = &d.reference {
        w.open("InformacionReferencia").e("NCFModificado", &r.encf_modified).e("FechaNCFModificado", &r.date_modified)
            .e("CodigoModificacion", &r.modification_code.to_string()).close("InformacionReferencia");
    }
    w.e("FechaHoraFirma", fecha_hora_firma);
    Ok(w.close("ECF").done())
}

fn totals(w: &mut XmlW, d: &EcfDoc, rates: bool) {
    let a = money::xml;
    let taxed = d.taxed_std_minor + d.taxed_red_minor;
    if taxed != 0 { w.e("MontoGravadoTotal", &a(taxed)); }
    if d.taxed_std_minor != 0 { w.e("MontoGravadoI1", &a(d.taxed_std_minor)); }
    if d.taxed_red_minor != 0 { w.e("MontoGravadoI2", &a(d.taxed_red_minor)); }
    if d.exempt_minor != 0 { w.e("MontoExento", &a(d.exempt_minor)); }
    if rates && d.taxed_std_minor != 0 { w.e("ITBIS1", "18"); }
    if rates && d.taxed_red_minor != 0 { w.e("ITBIS2", "16"); }
    if taxed != 0 { w.e("TotalITBIS", &a(d.itbis_std_minor + d.itbis_red_minor)); }
    if d.taxed_std_minor != 0 { w.e("TotalITBIS1", &a(d.itbis_std_minor)); }
    if d.taxed_red_minor != 0 { w.e("TotalITBIS2", &a(d.itbis_red_minor)); }
    if d.tip_minor > 0 {
        w.e("MontoImpuestoAdicional", &a(d.tip_minor)).open("ImpuestosAdicionales").open("ImpuestoAdicional").e("TipoImpuesto", propina::CODE);
        if rates { w.e("TasaImpuestoAdicional", propina::RATE); }
        w.e("OtrosImpuestosAdicionales", &a(d.tip_minor)).close("ImpuestoAdicional").close("ImpuestosAdicionales");
    }
}

/// RFCE (resumen factura de consumo < RD$250,000). Structure VERIFIED against "RFCE 32 v.1.0.xsd".
pub fn build_rfce(d: &EcfDoc, security_code: &str) -> Result<String> {
    ensure!(d.typ == 32, "RFCE is only for E32");
    ensure!(security_code.chars().count() == 6, "CodigoSeguridadeCF must be 6 characters");
    let buyer = d.comprador.as_ref().filter(|b| !blank(&b.rnc) || !blank(&b.name));
    let mut w = XmlW::default();
    w.open("RFCE").open("Encabezado").e("Version", "1.0")
        .open("IdDoc").e("TipoeCF", "32").e("eNCF", &d.encf).e("TipoIngresos", "01").e("TipoPago", &d.payment_type.to_string()).close("IdDoc")
        .open("Emisor").el("RNCEmisor", d.emisor.rnc.as_deref()).el("RazonSocialEmisor", trunc(d.emisor.name.as_deref(), 150).as_deref()).e("FechaEmision", &d.issue_date).close("Emisor")
        .open("Comprador").el("RNCComprador", buyer.and_then(|b| b.rnc.as_deref()).map(str::trim))
        .el("RazonSocialComprador", trunc(buyer.and_then(|b| b.name.as_deref()), 150).as_deref()).close("Comprador")
        .open("Totales");
    totals(&mut w, d, false);
    w.e("MontoTotal", &money::xml(d.total_minor)).close("Totales").e("CodigoSeguridadeCF", security_code).close("Encabezado");
    Ok(w.close("RFCE").done())
}

pub fn file_name(rnc_emisor: &str, encf: &str) -> String { format!("{rnc_emisor}{encf}.xml") }

/// QR "timbre" URLs (Descripción Técnica Servicios DGII: Consulta Timbre / Consulta Timbre FC), lowercase params, %20 for spaces.
pub mod qr_url {
    use crate::core::money;
    fn env(e: &str) -> &'static str { match e { "TESTECF" => "testecf", "CERTECF" => "certecf", _ => "ecf" } }
    /// java.net.URLEncoder (form encoding) with "+" → "%20".
    pub fn enc(s: &str) -> String {
        let mut o = String::new();
        for b in s.bytes() {
            match b { b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'*' | b'_' => o.push(b as char), b' ' => o.push_str("%20"), _ => o.push_str(&format!("%{b:02X}")) }
        }
        o
    }
    #[allow(clippy::too_many_arguments)]
    pub fn standard(e: &str, rnc_emisor: &str, rnc_comprador: Option<&str>, encf: &str, fecha_emision: &str, total_minor: i64, fecha_firma: &str, code: &str) -> String {
        format!("https://ecf.dgii.gov.do/{}/consultatimbre?rncemisor={rnc_emisor}&rnccomprador={}&encf={encf}&fechaemision={fecha_emision}&montototal={}&fechafirma={}&codigoseguridad={}",
            env(e), rnc_comprador.unwrap_or(""), money::xml(total_minor), enc(fecha_firma), enc(code))
    }
    pub fn consumo(e: &str, rnc_emisor: &str, encf: &str, total_minor: i64, code: &str) -> String {
        format!("https://fc.dgii.gov.do/{}/consultatimbrefc?rncemisor={rnc_emisor}&encf={encf}&montototal={}&codigoseguridad={}", env(e), money::xml(total_minor), enc(code))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn escaping_dates_and_units() {
        assert_eq!("a&amp;b&lt;c&gt;&#xD;", esc("a&b<c>\r"));
        assert!(fhf_ok("30-10-2026 10:00:00")); assert!(!fhf_ok("2026-10-30 10:00:00")); assert!(!fhf_ok("32-10-2026 10:00:00"));
        assert_eq!(1, credit_note_indicator("15-02-2026", "01-01-2026")); assert_eq!(0, credit_note_indicator("30-01-2026", "01-01-2026"));
        assert_eq!(Some(43), unit_code("und")); assert_eq!(Some(23), unit_code("LB")); assert_eq!(None, unit_code("X"));
        assert_eq!("30-10-2026%2010%3A00%3A00", qr_url::enc("30-10-2026 10:00:00")); assert_eq!("ab%2B%2F%3D", qr_url::enc("ab+/="));
    }
}
