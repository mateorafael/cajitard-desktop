//! TSPL for Rongta/TSC-class label printers. Port of `print/Tspl.kt`.
use super::escpos::Block;
use super::label;

fn latin1(s: &str) -> Vec<u8> { s.chars().map(|c| if (c as u32) < 256 { c as u32 as u8 } else { b'?' }).collect() }
fn q(s: &str) -> String { s.replace('"', "'").replace('^', " ").replace(['\r', '\n'], " ") }

pub struct Tspl { width_mm: u32, width_dots: i32 }
impl Tspl {
    pub fn new(paper_mm: u32) -> Self { Tspl { width_mm: label::width_mm(paper_mm), width_dots: label::width_dots_tspl(paper_mm) } }
    pub fn encode(&self, blocks: &[Block]) -> Vec<u8> {
        let mut body = String::new();
        let mut y = 20i32;
        for bl in blocks {
            match bl {
                Block::Text { text, big, .. } => {
                    let font = if *big { label::TSPL_BIG } else { label::TSPL_BODY };
                    let step = if *big { label::TSPL_BIG_H } else { label::TSPL_BODY_H } + label::PAD;
                    let cw = if *big { label::TSPL_BIG_W } else { label::TSPL_BODY_W };
                    for line in label::wrap(text, label::chars(self.width_dots, cw)) {
                        body.push_str(&format!("TEXT {},{y},\"{font}\",0,1,1,\"{}\"\r\n", label::MARGIN, q(&line)));
                        y += step;
                    }
                }
                Block::Pair2 { left, right, .. } => {
                    let (lefts, rx, right) = label::pair_lines(left, right, self.width_dots, label::TSPL_BODY_W);
                    let step = label::TSPL_BODY_H + label::PAD;
                    for (i, line) in lefts.iter().enumerate() {
                        body.push_str(&format!("TEXT {},{y},\"{}\",0,1,1,\"{}\"\r\n", label::MARGIN, label::TSPL_BODY, q(line)));
                        if i == 0 { body.push_str(&format!("TEXT {rx},{y},\"{}\",0,1,1,\"{}\"\r\n", label::TSPL_BODY, q(&right))); }
                        y += step;
                    }
                }
                Block::Rule => { body.push_str(&format!("BAR {},{y},{},3\r\n", label::MARGIN, self.width_dots - label::MARGIN * 2)); y += 16; }
                Block::Qr { data, .. } => {
                    let mag = 5;
                    body.push_str(&format!("QRCODE {},{y},L,{mag},A,0,\"{}\"\r\n", label::MARGIN, q(data)));
                    y += label::qr_advance(data, 'L', mag);
                }
                Block::Raster { height_px, .. } => y += *height_px as i32 + 8,
                Block::Feed => y += 40,
                Block::Cut => {}
            }
        }
        let length_mm = ((y + 40 + 7) / 8).max(40);
        latin1(&format!("SIZE {} mm, {length_mm} mm\r\nGAP 3 mm, 0\r\nDIRECTION 1\r\nCLS\r\n{body}PRINT 1,1\r\n", self.width_mm))
    }
}
