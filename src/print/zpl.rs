//! Minimal ZPL II. Port of `print/Zpl.kt`. We wrap in code (Rongta is picky about ^FB) and use ^A0N + ^CI28.
use super::escpos::Block;
use super::label;

fn esc(s: &str) -> String { s.replace(['^', '~', '\\'], " ") }

pub struct Zpl { pub cols: usize, width_dots: i32 }
impl Zpl {
    pub fn new(paper_mm: u32) -> Self { Zpl { cols: 48, width_dots: label::width_dots_zpl(paper_mm) } }
    pub fn encode(&self, blocks: &[Block]) -> Vec<u8> {
        let margin = label::MARGIN;
        let mut body = String::new();
        let mut y = 24i32;
        for bl in blocks {
            match bl {
                Block::Text { text, big, .. } => {
                    let h = if *big { label::ZPL_BIG_H } else { label::ZPL_BODY_H };
                    let cw = if *big { label::ZPL_BIG_W } else { label::ZPL_BODY_W };
                    for line in label::wrap(text, label::chars(self.width_dots, cw)) {
                        body.push_str(&format!("^FO{margin},{y}^A0N,{h},{h}^FD{}^FS", esc(&line)));
                        y += h + label::PAD;
                    }
                }
                Block::Pair2 { left, right, .. } => {
                    let h = label::ZPL_BODY_H;
                    let (lefts, rx, right) = label::pair_lines(left, right, self.width_dots, label::ZPL_BODY_W);
                    for (i, line) in lefts.iter().enumerate() {
                        body.push_str(&format!("^FO{margin},{y}^A0N,{h},{h}^FD{}^FS", esc(line)));
                        if i == 0 { body.push_str(&format!("^FO{rx},{y}^A0N,{h},{h}^FD{}^FS", esc(&right))); }
                        y += h + label::PAD;
                    }
                }
                Block::Rule => { body.push_str(&format!("^FO{margin},{y}^GB{},2,2^FS", self.width_dots - margin * 2)); y += 16; }
                Block::Qr { data, module } => {
                    let mag = (*module as i32).clamp(2, 10);
                    body.push_str(&format!("^FO{margin},{y}^BQN,2,{mag}^FDQA,{}^FS", esc(data)));
                    y += label::qr_advance(data, 'Q', mag);
                }
                Block::Raster { width_px, height_px, bits } => {
                    let hex: String = bits.iter().map(|b| format!("{b:02X}")).collect();
                    let bpr = (*width_px / 8).max(1);
                    body.push_str(&format!("^FO{margin},{y}^GFA,{},{},{bpr},{hex}^FS", bits.len(), bits.len()));
                    y += *height_px as i32 + 8;
                }
                Block::Feed => y += 48,
                Block::Cut => y += 80,
            }
        }
        let ll = (y + 40).max(240);
        format!("^XA^CI28^PW{}^LL{ll}^LH0,0{body}^XZ", self.width_dots).into_bytes()
    }
}
