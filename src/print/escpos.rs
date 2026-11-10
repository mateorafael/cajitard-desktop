//! Pure ESC/POS encoder (Epson-compatible), port of `print/EscPos.kt`. Paper: 58mm = 32 cols, 80mm = 48 cols (Font A).

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text { text: String, align: u8, bold: bool, big: bool },
    Pair2 { left: String, right: String, bold: bool },
    Rule,
    Qr { data: String, module: u8 },
    /// 1-bit image (the business logo), row-major, MSB = leftmost pixel, `width_px` a multiple of 8.
    Raster { width_px: u32, height_px: u32, bits: Vec<u8> },
    Feed,
    Cut,
}
impl Block {
    pub fn text(t: impl Into<String>) -> Block { Block::Text { text: t.into(), align: 0, bold: false, big: false } }
    pub fn center(t: impl Into<String>) -> Block { Block::Text { text: t.into(), align: 1, bold: false, big: false } }
    pub fn center_bold(t: impl Into<String>) -> Block { Block::Text { text: t.into(), align: 1, bold: true, big: false } }
    pub fn pair(l: impl Into<String>, r: impl Into<String>) -> Block { Block::Pair2 { left: l.into(), right: r.into(), bold: false } }
}

pub struct EscPos { pub cols: usize, out: Vec<u8> }
impl EscPos {
    pub fn new(paper_mm: u32) -> Self { EscPos { cols: if paper_mm >= 80 { 48 } else { 32 }, out: vec![] } }

    pub fn pair(&self, l: &str, r: &str) -> String {
        let (lc, rc) = (l.chars().count(), r.chars().count());
        let room = self.cols as isize - rc as isize - 1;
        let left: String = if lc as isize > room { l.chars().take(room.max(1) as usize).collect() } else { l.to_string() };
        let pad = (self.cols as isize - left.chars().count() as isize - rc as isize).max(1) as usize;
        format!("{left}{}{r}", " ".repeat(pad))
    }
    pub fn wrap(&self, s: &str) -> Vec<String> {
        let ch: Vec<char> = s.chars().collect();
        if ch.is_empty() { return vec![String::new()]; }
        ch.chunks(self.cols).map(|c| c.iter().collect()).collect()
    }

    fn b(&mut self, v: &[u8]) { self.out.extend_from_slice(v); }
    fn text_bytes(&mut self, s: &str) {
        // WPC1252 for accents/ñ (ESC t 16). Characters outside Latin-1 become '?'.
        for c in s.chars() { let u = c as u32; self.out.push(if u < 256 { u as u8 } else { b'?' }); }
    }
    pub fn encode(mut self, blocks: &[Block]) -> Vec<u8> {
        self.b(&[0x1B, 0x40]); self.b(&[0x1B, 0x74, 16]);
        for bl in blocks {
            match bl {
                Block::Text { text, align, bold, big } => {
                    self.b(&[0x1B, 0x61, *align]); self.b(&[0x1B, 0x45, *bold as u8]); self.b(&[0x1D, 0x21, if *big { 0x11 } else { 0 }]);
                    for l in self.wrap(text) { self.text_bytes(&l); self.b(&[0x0A]); }
                    self.b(&[0x1D, 0x21, 0]); self.b(&[0x1B, 0x45, 0]);
                }
                Block::Pair2 { left, right, bold } => {
                    self.b(&[0x1B, 0x61, 0]); self.b(&[0x1B, 0x45, *bold as u8]);
                    let l = self.pair(left, right); self.text_bytes(&l); self.b(&[0x0A]); self.b(&[0x1B, 0x45, 0]);
                }
                Block::Rule => { self.b(&[0x1B, 0x61, 0]); let r = "-".repeat(self.cols); self.text_bytes(&r); self.b(&[0x0A]); }
                Block::Qr { data, module } => { self.b(&[0x1B, 0x61, 1]); self.qr(data, *module); self.b(&[0x0A]); self.b(&[0x1B, 0x61, 0]); }
                Block::Raster { width_px, height_px, bits } => {
                    let xb = width_px / 8;
                    self.b(&[0x1B, 0x61, 1]); self.b(&[0x1D, 0x76, 0x30, 0x00, (xb & 0xFF) as u8, (xb >> 8) as u8, (height_px & 0xFF) as u8, (height_px >> 8) as u8]);
                    self.b(bits); self.b(&[0x0A]); self.b(&[0x1B, 0x61, 0]);
                }
                Block::Feed => self.b(&[0x1B, 0x64, 3]),
                Block::Cut => { self.b(&[0x1B, 0x64, 3]); self.b(&[0x1D, 0x56, 0x42, 0x00]); }
            }
        }
        self.out
    }
    /// Threshold grayscale (0..255, row-major) into a GS v 0 raster (EscPos.toRaster).
    pub fn to_raster(gray: &[u8], w: u32, h: u32) -> Block {
        let wb = w.div_ceil(8); let mut bits = vec![0u8; (wb * h) as usize];
        for y in 0..h { for x in 0..w { if gray[(y * w + x) as usize] < 128 { bits[(y * wb + x / 8) as usize] |= 0x80 >> (x % 8); } } }
        Block::Raster { width_px: wb * 8, height_px: h, bits }
    }
    /// GS ( k: model 2, module size, error correction M, store, print.
    fn qr(&mut self, data: &str, module: u8) {
        let d = data.as_bytes(); let len = d.len() + 3;
        self.b(&[0x1D, 0x28, 0x6B, 4, 0, 0x31, 0x41, 0x32, 0]);
        self.b(&[0x1D, 0x28, 0x6B, 3, 0, 0x31, 0x43, module]);
        self.b(&[0x1D, 0x28, 0x6B, 3, 0, 0x31, 0x45, 0x31]);
        self.b(&[0x1D, 0x28, 0x6B, (len % 256) as u8, (len / 256) as u8, 0x31, 0x50, 0x30]); self.b(d);
        self.b(&[0x1D, 0x28, 0x6B, 3, 0, 0x31, 0x51, 0x30]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn raster_logo_is_gs_v_0() {
        let r = EscPos::to_raster(&[0, 255, 0, 255, 255, 255, 255, 255, 255, 0], 10, 1);
        assert_eq!(Block::Raster { width_px: 16, height_px: 1, bits: vec![0b1010_0000, 0b0100_0000] }, r);
        let b = EscPos::new(58).encode(&[r]);
        assert!(b.windows(8).any(|w| w == [0x1D, 0x76, 0x30, 0, 2, 0, 1, 0]));
    }
    #[test] fn pair_pads_and_truncates() {
        let e = EscPos::new(58);
        assert_eq!(32, e.pair("Café", "354.00").chars().count());
        assert_eq!("Café                      354.00", e.pair("Café", "354.00"));
        let long = e.pair(&"x".repeat(40), "1.00"); assert_eq!(32, long.chars().count()); assert!(long.ends_with(" 1.00"));
    }
    #[test] fn encode_starts_with_init_and_ends_with_cut() {
        let b = EscPos::new(80).encode(&[Block::center_bold("Hola ñ"), Block::Cut]);
        assert_eq!(&b[..2], &[0x1B, 0x40]); assert_eq!(&b[b.len() - 4..], &[0x1D, 0x56, 0x42, 0x00]);
        assert!(b.contains(&0xF1)); // ñ in WPC1252
    }
}
