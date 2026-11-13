//! Picks ESC/POS (58/80 mm receipts) vs label dialect (RP425 / RLabel). Port of `print/PrintJob.kt`.
use super::escpos::{Block, EscPos};
use super::tspl::Tspl;
use super::zpl::Zpl;
use regex::Regex;
use std::sync::OnceLock;

pub const LANG_ESC: &str = "escpos";
pub const LANG_ZPL: &str = "zpl";

fn label_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)RP4(00|10|15|20|21A?|25)|RLABEL").unwrap())
}

pub fn is_label_printer(name: Option<&str>) -> bool { label_re().is_match(name.unwrap_or("")) }

pub fn prefer_ble(name: Option<&str>) -> bool {
    is_label_printer(name) || name.unwrap_or("").to_ascii_uppercase().contains("BLE")
}

pub fn logo_max_px(paper_mm: u32, lang: Option<&str>) -> u32 {
    if lang == Some(LANG_ZPL) || paper_mm >= 100 { 128 }
    else if paper_mm >= 80 { 384 }
    else { 256 }
}

pub fn lang(device_name: Option<&str>, paper_mm: u32, saved: Option<&str>) -> &'static str {
    let s = saved.map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    let s = s.trim();
    if s == LANG_ZPL { return LANG_ZPL; }
    if s == LANG_ESC { return LANG_ESC; }
    if is_label_printer(device_name) || paper_mm >= 100 { LANG_ZPL } else { LANG_ESC }
}

/// Label jobs: TSPL then ZPL so whichever firmware language is active can print.
pub fn encode(blocks: &[Block], paper_mm: u32, lang: &str) -> Vec<u8> {
    if lang == LANG_ZPL {
        let mut v = Tspl::new(paper_mm).encode(blocks);
        v.extend(Zpl::new(paper_mm).encode(blocks));
        v
    } else {
        EscPos::new(paper_mm).encode(blocks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print::label;
    use crate::print::tspl::Tspl;
    use crate::print::zpl::Zpl;
    use crate::print::escpos::EscPos;

    fn latin(bytes: &[u8]) -> String { bytes.iter().map(|&b| char::from(b)).collect() }
    fn utf8(bytes: &[u8]) -> String { String::from_utf8_lossy(bytes).into_owned() }

    #[test] fn rp425_name_selects_zpl() {
        assert_eq!(LANG_ZPL, lang(Some("RP425"), 58, None));
        assert_eq!(LANG_ZPL, lang(Some("RP425-BLE"), 80, None));
        assert_eq!(LANG_ZPL, lang(Some("Rongta RP421A"), 58, None));
        assert!(is_label_printer(Some("RP425")));
        assert!(!is_label_printer(Some("RP80")));
        assert!(!is_label_printer(Some("MTP-II")));
    }
    #[test] fn paper_108_selects_zpl_even_without_name() {
        assert_eq!(LANG_ZPL, lang(None, 108, None));
        assert_eq!(LANG_ESC, lang(None, 80, None));
        assert_eq!(LANG_ESC, lang(Some("MTP-II"), 58, None));
    }
    #[test] fn saved_lang_overrides_name() {
        assert_eq!(LANG_ESC, lang(Some("RP425"), 108, Some("escpos")));
        assert_eq!(LANG_ZPL, lang(Some("MTP-II"), 58, Some("zpl")));
    }
    #[test] fn zpl_job_is_a_label_not_escpos() {
        let blocks = vec![
            Block::Text { text: "CajitaRD".into(), align: 1, bold: true, big: true },
            Block::pair("ITBIS", "18.00"),
            Block::Qr { data: "https://dgii.gov.do".into(), module: 5 },
            Block::Cut,
        ];
        assert!(prefer_ble(Some("RP425")));
        assert!(prefer_ble(Some("Foo-BLE")));
        assert!(!prefer_ble(Some("MTP-II")));
        let zpl = latin(&encode(&blocks, 108, LANG_ZPL));
        assert!(zpl.contains("SIZE "));
        assert!(zpl.contains("PRINT 1,1"));
        assert!(zpl.contains("^XA"));
        assert!(zpl.contains("^XZ"));
        assert!(zpl.contains("CajitaRD"));
        assert!(zpl.contains("^BQ"));
        assert!(zpl.contains("https://dgii.gov.do"));
        assert!(!zpl.contains('\u{1b}'));
        let esc = encode(&blocks, 58, LANG_ESC);
        assert_eq!(0x1B, esc[0]);
        assert_eq!(0x40, esc[1]);
        assert_eq!(EscPos::new(58).encode(&blocks), esc);
    }
    #[test] fn logo_is_small_only_on_label_printers() {
        assert_eq!(128, logo_max_px(108, None));
        assert_eq!(128, logo_max_px(58, Some(LANG_ZPL)));
        assert_eq!(256, logo_max_px(58, None));
        assert_eq!(256, logo_max_px(58, Some(LANG_ESC)));
        assert_eq!(384, logo_max_px(80, None));
        assert_eq!(384, logo_max_px(80, Some(LANG_ESC)));
        assert_eq!(128, logo_max_px(80, Some(LANG_ZPL)));
    }
    #[test] fn label_text_is_readable_middle_size() {
        let job = latin(&encode(&[
            Block::text("Hola"),
            Block::Text { text: "Titulo".into(), align: 1, bold: true, big: true },
        ], 108, LANG_ZPL));
        assert!(job.contains("\"4\",0,1,1"));
        assert!(job.contains("\"5\",0,1,1"));
        assert!(!job.contains(",0,2,2"));
        assert!(job.contains("^CI28"));
        assert!(job.contains("^A0N,34,34"));
        assert!(job.contains("^A0N,48,48"));
        assert!(!job.contains("^A0N,80,80"));
    }
    #[test] fn long_names_wrap_instead_of_being_cut() {
        let name = "Electric Margarita con alcohol";
        let job = latin(&encode(&[Block::text(name), Block::pair(format!("1 {name}"), "300.00")], 108, LANG_ZPL));
        assert!(job.contains("Electric"));
        assert!(job.contains("Margarita"));
        assert!(job.contains("alcohol"));
        assert!(!job.contains("Electric Margari\""));
        assert_eq!(2, job.matches("300.00").count());
        let tspl = job.split("^XA").next().unwrap();
        let re = regex::Regex::new(r#"TEXT (\d+),\d+,"4",0,1,1,"300.00""#).unwrap();
        let right_x: i32 = re.captures(tspl).unwrap()[1].parse().unwrap();
        assert!(right_x > 400);
        assert!(right_x + 6 * 24 <= 832 - 24);
    }
    #[test] fn label_length_grows_with_content() {
        let short = latin(&Tspl::new(108).encode(&[Block::text("Hola")]));
        let mut long_blocks: Vec<Block> = (0..20).map(|i| Block::text(format!("Linea {i}"))).collect();
        long_blocks.push(Block::Qr { data: "https://dgii.gov.do".into(), module: 5 });
        let long = latin(&Tspl::new(108).encode(&long_blocks));
        let re = regex::Regex::new(r"SIZE 104 mm, (\d+) mm").unwrap();
        let short_mm: i32 = re.captures(&short).unwrap()[1].parse().unwrap();
        let long_mm: i32 = re.captures(&long).unwrap()[1].parse().unwrap();
        assert!(short_mm < long_mm, "{short_mm} < {long_mm}");
        assert!(short_mm >= 40);
    }
    #[test] fn qr_leaves_quiet_zone_before_the_next_line() {
        let url = "https://fc.dgii.gov.do/testecf/consultatimbrefc?rncemisor=131000002&encf=E320000000123&montototal=704.00&codigoseguridad=A1B2C3";
        let blocks = [Block::Qr { data: url.into(), module: 6 }, Block::text("Código de seguridad: A1B2C3")];
        let z_need = label::qr_advance(url, 'Q', 6);
        let t_need = label::qr_advance(url, 'L', 5);
        assert_eq!(label::qr_modules(url, 'Q') * 6 + 4 * 6 + 16, z_need);
        assert!(z_need > 6 * 50 + 24, "ZPL advance {z_need}");
        assert!(t_need > 180, "TSPL advance {t_need}");

        let zpl = utf8(&Zpl::new(108).encode(&blocks));
        let z_qr: i32 = regex::Regex::new(r"\^FO24,(\d+)\^BQN,2,6").unwrap().captures(&zpl).unwrap()[1].parse().unwrap();
        let z_tx: i32 = regex::Regex::new(r"\^FO24,(\d+)\^A0N,\d+,\d+\^FDCódigo de seguridad").unwrap().captures(&zpl).unwrap()[1].parse().unwrap();
        assert!(z_tx >= z_qr + z_need, "ZPL text at {z_tx}, QR at {z_qr}, need {z_need}");

        let tspl = latin(&Tspl::new(108).encode(&blocks));
        let t_qr: i32 = regex::Regex::new(r"QRCODE 24,(\d+),L,5,").unwrap().captures(&tspl).unwrap()[1].parse().unwrap();
        let t_tx: i32 = regex::Regex::new(r#"TEXT 24,(\d+),"4",0,1,1,"Código de seguridad"#).unwrap().captures(&tspl).unwrap()[1].parse().unwrap();
        assert!(t_tx >= t_qr + t_need, "TSPL text at {t_tx}, QR at {t_qr}, need {t_need}");
    }
    #[test] fn zpl_strips_caret_so_commands_cannot_be_injected() {
        let zpl = utf8(&encode(&[Block::text("a^FDbomb^FS")], 108, LANG_ZPL));
        assert!(!zpl.contains("^FDbomb"));
        assert!(zpl.contains("a FDbomb FS") || zpl.contains("abomb"));
    }
}
