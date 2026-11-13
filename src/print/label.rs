//! Shared 203 dpi (8 dots/mm) metrics for TSPL and ZPL label jobs. Port of `print/Label.kt`.
use qrcode::{EcLevel, QrCode};

pub const MARGIN: i32 = 24;
pub const PAD: i32 = 8;

/// TSPL built-in fonts at mag 1,1: font 4 = 24×32 (~4 mm), font 5 = 32×48 (~6 mm).
pub const TSPL_BODY: &str = "4";
pub const TSPL_BIG: &str = "5";
pub const TSPL_BODY_W: i32 = 24;
pub const TSPL_BODY_H: i32 = 32;
pub const TSPL_BIG_W: i32 = 32;
pub const TSPL_BIG_H: i32 = 48;

/// ZPL font 0 heights matched to those sizes (~4 mm body, ~6 mm title).
pub const ZPL_BODY_H: i32 = 34;
pub const ZPL_BIG_H: i32 = 48;
pub const ZPL_BODY_W: i32 = 20;
pub const ZPL_BIG_W: i32 = 28;

pub fn width_mm(paper_mm: u32) -> u32 {
    if paper_mm >= 100 { 104 } else if paper_mm >= 80 { 80 } else { 58 }
}
pub fn width_dots_tspl(paper_mm: u32) -> i32 { (width_mm(paper_mm) * 8) as i32 }
pub fn width_dots_zpl(paper_mm: u32) -> i32 {
    if paper_mm >= 100 { 812 } else if paper_mm >= 80 { 576 } else { 384 }
}
pub fn chars(width_dots: i32, char_w: i32) -> usize {
    ((width_dots - MARGIN * 2) / char_w).max(8) as usize
}

pub fn wrap(s: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 { return vec![s.to_string()]; }
    let mut out = Vec::new();
    let mut rest = s.to_string();
    while rest.chars().count() > max_chars {
        let slice: String = rest.chars().take(max_chars).collect();
        let n = match slice.rfind(' ') {
            Some(i) if slice[..i].chars().count() >= max_chars / 2 => i,
            _ => slice.len(),
        };
        out.push(rest[..n].trim_end().to_string());
        rest = rest[n..].trim_start().to_string();
    }
    if !rest.is_empty() { out.push(rest); }
    if out.is_empty() { out.push(String::new()); }
    out
}

/// Left wraps; the price stays on the first line, flush right.
pub fn pair_lines(left: &str, right: &str, width_dots: i32, char_w: i32) -> (Vec<String>, i32, String) {
    let r: String = right.chars().take(14).collect();
    let rx = width_dots - MARGIN - r.chars().count() as i32 * char_w;
    let left_max = ((rx - MARGIN - char_w) / char_w).max(8) as usize;
    (wrap(left, left_max), rx.max(MARGIN), r)
}

/// Module count of a Model 2 QR for `data` at the given ECC (L/M/Q/H).
pub fn qr_modules(data: &str, ecc: char) -> i32 {
    let level = match ecc.to_ascii_uppercase() {
        'L' => EcLevel::L,
        'M' => EcLevel::M,
        'H' => EcLevel::H,
        _ => EcLevel::Q,
    };
    QrCode::with_error_correction_level(data.as_bytes(), level).map(|q| q.width() as i32).unwrap_or(77)
}

/// Y advance after a QR: modules × mag, plus a 4-module quiet zone and `spacing` dots.
pub fn qr_advance(data: &str, ecc: char, mag: i32) -> i32 {
    let m = mag.max(1);
    qr_modules(data, ecc) * m + 4 * m + 16
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn wrap_breaks_on_spaces() {
        assert_eq!(wrap("Electric Margarita con alcohol", 20), vec!["Electric Margarita".to_string(), "con alcohol".to_string()]);
        assert_eq!(wrap("Hola", 20), vec!["Hola".to_string()]);
    }
}
