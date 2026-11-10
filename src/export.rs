//! PDF and Excel export without paid libraries — ports of `export/Pdf.kt` (PdfReport) and `export/Xlsx.kt` (XlsxWriter).
use anyhow::Result;
use std::io::{Cursor, Write};

pub type Sections = Vec<(String, Vec<(String, String)>)>;

// ---------------- XLSX ----------------
#[derive(Clone, Debug, PartialEq)]
pub enum Cell { S(String), N(f64) }
pub struct Sheet { pub name: String, pub rows: Vec<Vec<Cell>> }

fn esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }
fn col(i: usize) -> String { let mut n = i + 1; let mut s = String::new(); while n > 0 { let r = (n - 1) % 26; s.insert(0, (b'A' + r as u8) as char); n = (n - 1) / 26; } s }

/// Minimal .xlsx (inline strings, numbers). Opens in Excel, LibreOffice and Google Sheets.
pub fn xlsx(sheets: &[Sheet]) -> Result<Vec<u8>> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default();
    let x = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";
    let mut put = |n: &str, s: String| -> Result<()> { z.start_file(n, opt)?; z.write_all(s.as_bytes())?; Ok(()) };
    put("[Content_Types].xml", format!("{x}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>{}</Types>",
        (0..sheets.len()).map(|i| format!("<Override PartName=\"/xl/worksheets/sheet{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>", i + 1)).collect::<String>()))?;
    put("_rels/.rels", format!("{x}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"))?;
    put("xl/workbook.xml", format!("{x}<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>{}</sheets></workbook>",
        sheets.iter().enumerate().map(|(i, s)| format!("<sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"/>", esc(&s.name.chars().take(31).collect::<String>()), i + 1, i + 1)).collect::<String>()))?;
    put("xl/_rels/workbook.xml.rels", format!("{x}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{}</Relationships>",
        (0..sheets.len()).map(|i| format!("<Relationship Id=\"rId{0}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{0}.xml\"/>", i + 1)).collect::<String>()))?;
    for (si, s) in sheets.iter().enumerate() {
        let mut b = format!("{x}<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>");
        for (ri, row) in s.rows.iter().enumerate() {
            b += &format!("<row r=\"{}\">", ri + 1);
            for (ci, c) in row.iter().enumerate() {
                let r = format!("{}{}", col(ci), ri + 1);
                match c { Cell::S(v) => b += &format!("<c r=\"{r}\" t=\"inlineStr\"><is><t>{}</t></is></c>", esc(v)), Cell::N(v) => b += &format!("<c r=\"{r}\"><v>{v}</v></c>") }
            }
            b += "</row>";
        }
        b += "</sheetData></worksheet>";
        put(&format!("xl/worksheets/sheet{}.xml", si + 1), b)?;
    }
    Ok(z.finish()?.into_inner())
}

// ---------------- PDF ----------------
/// Helvetica advance widths (1/1000 em) for ASCII 32..126; accented letters use their base letter.
const HELV: [u16; 95] = [278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556, 556, 556,
    278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944,
    667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556,
    500, 722, 500, 500, 500, 334, 260, 334, 584];
fn base(c: char) -> char {
    match c { 'á' | 'à' | 'ä' | 'â' => 'a', 'é' | 'è' | 'ë' | 'ê' => 'e', 'í' | 'ì' | 'ï' | 'î' => 'i', 'ó' | 'ò' | 'ö' | 'ô' => 'o', 'ú' | 'ù' | 'ü' | 'û' => 'u', 'ñ' => 'n',
        'Á' => 'A', 'É' => 'E', 'Í' => 'I', 'Ó' => 'O', 'Ú' | 'Ü' => 'U', 'Ñ' => 'N', '¿' => '?', '¡' => '!', '·' => '.', '×' => 'x', _ => c }
}
pub fn text_width(s: &str, size: f32) -> f32 {
    s.chars().map(|c| { let b = base(c) as u32; if (32..127).contains(&b) { HELV[(b - 32) as usize] } else { 556 } } as f32).sum::<f32>() * size / 1000.0
}
/// PDF string literal in WinAnsiEncoding (cp1252); unknown characters become '?'.
fn pdf_str(s: &str) -> Vec<u8> {
    let mut o = vec![b'('];
    for c in s.chars() {
        let b = match c { '−' | '–' | '—' => b'-', '€' => 0x80, '•' => 0x95, '…' => 0x85, c if (c as u32) < 256 => c as u32 as u8, _ => b'?' };
        if matches!(b, b'(' | b')' | b'\\') { o.push(b'\\'); }
        o.push(b);
    }
    o.push(b')'); o
}

/// Simple text-table PDF (A4 portrait): title, then sections of label … value rows. Same layout as the Android PdfReport.
pub fn pdf(title: &str, sections: &Sections) -> Vec<u8> {
    let (w, h, m) = (595.0f32, 842.0f32, 40.0f32);
    let mut pages: Vec<Vec<u8>> = vec![vec![]];
    let mut y = m + 10.0;
    fn txt(p: &mut Vec<u8>, font: &str, size: f32, x: f32, y_top: f32, h: f32, s: &str) {
        p.extend(format!("BT /{font} {size} Tf {x:.2} {:.2} Td ", h - y_top).as_bytes()); p.extend(pdf_str(s)); p.extend(b" Tj ET\n");
    }
    let ensure = |pages: &mut Vec<Vec<u8>>, y: &mut f32, dy: f32| { if *y + dy > h - m { pages.push(vec![]); *y = m + 10.0; } };
    txt(pages.last_mut().unwrap(), "F2", 18.0, m, y, h, title); y += 28.0;
    for (head, rows) in sections {
        ensure(&mut pages, &mut y, 30.0); txt(pages.last_mut().unwrap(), "F2", 13.0, m, y, h, head); y += 18.0;
        for (l, r) in rows {
            ensure(&mut pages, &mut y, 15.0);
            let p = pages.last_mut().unwrap();
            txt(p, "F1", 10.5, m, y, h, &l.chars().take(70).collect::<String>());
            txt(p, "F1", 10.5, w - m - text_width(r, 10.5), y, h, r); y += 14.0;
        }
        y += 10.0;
    }
    // objects: 1 catalog, 2 pages, 3 F1, 4 F2, then (page, content) pairs
    let n = pages.len();
    let mut objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{}] /Count {n} >>", (0..n).map(|i| format!("{} 0 R", 5 + 2 * i)).collect::<Vec<_>>().join(" ")).into_bytes(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".to_vec(),
    ];
    for (i, c) in pages.iter().enumerate() {
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R >>", 6 + 2 * i).into_bytes());
        let mut s = format!("<< /Length {} >>\nstream\n", c.len()).into_bytes(); s.extend(c); s.extend(b"endstream"); objs.push(s);
    }
    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offs = vec![];
    for (i, o) in objs.iter().enumerate() { offs.push(out.len()); out.extend(format!("{} 0 obj\n", i + 1).as_bytes()); out.extend(o); out.extend(b"\nendobj\n"); }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs { out.extend(format!("{o:010} 00000 n \n").as_bytes()); }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn xlsx_is_a_zip_with_the_sheets() {
        let b = xlsx(&[Sheet { name: "Resumen".into(), rows: vec![vec![Cell::S("Total <neto>".into()), Cell::N(12.5)]] }, Sheet { name: "Ventas".into(), rows: vec![] }]).unwrap();
        let mut z = zip::ZipArchive::new(Cursor::new(b)).unwrap();
        let mut s = String::new(); std::io::Read::read_to_string(&mut z.by_name("xl/worksheets/sheet1.xml").unwrap(), &mut s).unwrap();
        assert!(s.contains("<c r=\"A1\" t=\"inlineStr\"><is><t>Total &lt;neto&gt;</t></is></c><c r=\"B1\"><v>12.5</v></c>"));
        assert!(z.by_name("xl/worksheets/sheet2.xml").is_ok());
        assert_eq!("AA", col(26)); assert_eq!("Z", col(25));
    }
    #[test] fn pdf_has_xref_pages_and_text() {
        let rows: Vec<(String, String)> = (0..120).map(|i| (format!("Línea {i} (ñ)"), format!("RD${i}.00"))).collect();
        let b = pdf("CajitaRD · Marzo", &vec![("Resumen".into(), rows)]);
        let s = String::from_utf8_lossy(&b);
        assert!(s.starts_with("%PDF-1.4")); assert!(s.ends_with("%%EOF\n")); assert!(s.contains("/Count 3"));
        assert!(b.windows(3).any(|w| w == b"\xF1\\)")); // ñ in WinAnsi, ')' escaped
        let at: usize = s.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert_eq!(&b[at..at + 4], b"xref");
    }
}
