//! All money is i64 minor units (centavos). Quantities are i64 thousandths. Rates are basis points.
//! Port of `core/Money.kt`: identical rounding (half away from zero) and formatting.

/// Round a/b half away from zero, exact integer math.
pub fn div_round(a: i64, b: i64) -> i64 {
    assert!(b != 0);
    let sign = if (a < 0) ^ (b < 0) { -1 } else { 1 };
    let (aa, bb) = (a.abs(), b.abs());
    sign * ((aa * 2 + bb) / (bb * 2))
}

/// qty (thousandths) × unit price (minor) → minor, rounded half-up.
pub fn extend(qty_milli: i64, unit_minor: i64) -> i64 { div_round(qty_milli * unit_minor, 1000) }

pub fn pct(amount_minor: i64, bp: i32) -> i64 { div_round(amount_minor * bp as i64, 10_000) }

/// Price that includes ITBIS → pre-tax base.
pub fn remove_tax(gross_minor: i64, bp: i32) -> i64 { div_round(gross_minor * 10_000, 10_000 + bp as i64) }

/// "1234.5" / "1.234,50" style input → minor units. '.' or ',' as decimal separator (last one wins).
pub fn parse_minor(input: &str) -> Option<i64> { parse_scaled(input, 2) }
pub fn parse_qty_milli(input: &str) -> Option<i64> { parse_scaled(input, 3) }

fn parse_scaled(input: &str, scale: usize) -> Option<i64> {
    let s: String = input.trim().replace(' ', "").replace("RD$", "");
    if s.is_empty() { return None; }
    let neg = s.starts_with('-');
    let body = s.trim_start_matches('-');
    let last_sep = body.rfind(['.', ',']);
    let (ip, fp): (String, String) = match last_sep {
        Some(i) if body.len() - i - 1 <= scale => (body[..i].replace(['.', ','], ""), body[i + 1..].to_string()),
        _ => (body.replace(['.', ','], ""), String::new()),
    };
    if ip.is_empty() && fp.is_empty() { return None; }
    if !ip.chars().chain(fp.chars()).all(|c| c.is_ascii_digit()) { return None; }
    let ipv: i64 = if ip.is_empty() { 0 } else { ip.parse().ok()? };
    let mut f = fp.clone();
    while f.len() < scale { f.push('0'); }
    let fv: i64 = if f.is_empty() { 0 } else { f.parse().ok()? };
    let v = ipv * 10i64.pow(scale as u32) + fv;
    Some(if neg { -v } else { v })
}

/// 123456 → "1,234.56" (DGII amount style uses '.' decimals).
pub fn format_g(minor: i64, grouping: bool) -> String {
    let neg = minor < 0;
    let a = minor.unsigned_abs();
    let ip = (a / 100).to_string();
    let g = if grouping {
        let b = ip.as_bytes();
        let mut out = String::new();
        for (i, c) in b.iter().enumerate() {
            if i > 0 && (b.len() - i) % 3 == 0 { out.push(','); }
            out.push(*c as char);
        }
        out
    } else { ip };
    format!("{}{}.{:02}", if neg { "-" } else { "" }, g, a % 100)
}
pub fn format(minor: i64) -> String { format_g(minor, true) }
pub fn format_rd(minor: i64) -> String { format!("RD${}", format(minor)) }
/// Plain XML decimal, e.g. 2050.00
pub fn xml(minor: i64) -> String { format_g(minor, false) }

pub fn format_qty(milli: i64) -> String {
    let a = milli.unsigned_abs();
    let frac = format!("{:03}", a % 1000);
    let frac = frac.trim_end_matches('0');
    format!("{}{}{}", if milli < 0 { "-" } else { "" }, a / 1000, if frac.is_empty() { String::new() } else { format!(".{frac}") })
}

/// e-CF CantidadItem: at most 2 decimals, so 3-decimal weights are rounded half-up.
pub fn xml_qty(milli: i64) -> String {
    let a = milli.unsigned_abs();
    let c = (a + 5) / 10;
    format!("{}{}.{:02}", if milli < 0 { "-" } else { "" }, c / 100, c % 100)
}

#[cfg(test)]
mod tests {
    use super::*;
    // MoneyCartTest.kt
    #[test] fn rounding_half_away_from_zero() {
        assert_eq!(3, div_round(5, 2)); assert_eq!(-3, div_round(-5, 2)); assert_eq!(2, div_round(7, 4)); assert_eq!(1, div_round(5, 4));
    }
    #[test] fn parse_and_format() {
        assert_eq!(Some(123456), parse_minor("1,234.56")); assert_eq!(Some(1000), parse_minor("10")); assert_eq!(None, parse_minor("abc"));
        assert_eq!(Some(1500), parse_qty_milli("1.5")); assert_eq!("1,234.56", format(123456)); assert_eq!("-0.05", format(-5)); assert_eq!("RD$10.00", format_rd(1000));
    }
    #[test] fn bulk_extension() { assert_eq!(14963, extend(2_345, 6_381)); }
    #[test] fn qty_formats() {
        assert_eq!("2.345", format_qty(2345)); assert_eq!("3", format_qty(3000)); assert_eq!("2.35", xml_qty(2345)); assert_eq!("1.00", xml_qty(1000));
        assert_eq!("1234567.89", xml(123456789));
    }
}
