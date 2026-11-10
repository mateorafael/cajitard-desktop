//! Plain RNC / cédula checks (core/Rnc.kt). Length is a hard rule; the check digit only produces a gentle warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check { Empty, TooShort, TooLong, BadLength, Ok, CheckDigitWarn }
pub fn check(raw: &str) -> Check {
    let d: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    match d.len() {
        0 => Check::Empty, 1..=8 => Check::TooShort, 10 => Check::BadLength, n if n > 11 => Check::TooLong,
        9 => if rnc_digit_ok(&d) { Check::Ok } else { Check::CheckDigitWarn },
        _ => if cedula_digit_ok(&d) { Check::Ok } else { Check::CheckDigitWarn },
    }
}
pub fn usable(raw: &str) -> bool { matches!(check(raw), Check::Ok | Check::CheckDigitWarn) }
fn dg(d: &str, i: usize) -> i32 { (d.as_bytes()[i] - b'0') as i32 }
/// RNC: weights 7,9,8,6,5,4,3,2 over the first 8 digits, mod 11.
pub fn rnc_digit_ok(d: &str) -> bool {
    let w = [7, 9, 8, 6, 5, 4, 3, 2];
    let r = (0..8).map(|i| dg(d, i) * w[i]).sum::<i32>() % 11;
    (match r { 0 => 2, 1 => 1, _ => 11 - r }) == dg(d, 8)
}
/// Cédula: Luhn over the first 10 digits.
pub fn cedula_digit_ok(d: &str) -> bool {
    let s: i32 = (0..10).map(|i| { let p = dg(d, i) * if i % 2 == 0 { 1 } else { 2 }; if p > 9 { p - 9 } else { p } }).sum();
    (10 - s % 10) % 10 == dg(d, 10)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn rnc_and_cedula() {
        assert_eq!(Check::Empty, check("")); assert_eq!(Check::TooShort, check("1234")); assert_eq!(Check::BadLength, check("1234567890"));
        assert_eq!(Check::TooLong, check("123456789012")); assert_eq!(Check::Ok, check("131000002")); assert!(usable("101000001"));
        assert_eq!(Check::Ok, check("001-0000001-7")); assert!(!usable("12"));
    }
}
