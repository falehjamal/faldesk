//! Menggambar bilah jendela sesi di memori: kotak, garis, dan tulisan.
use crate::font;
use ab_glyph::{Font, FontVec, PxScale, ScaleFont, VariableFont};

pub type Rgb = [u8; 3];
pub type Rect = crate::gpu::RECT;

pub struct Canvas { pub w: i32, pub h: i32, /** BGRA rapat. */ pub px: Vec<u8> }

impl Canvas {
    pub fn new(w: i32, h: i32, back: Rgb) -> Self {
        let (w, h) = (w.max(1), h.max(1));
        Self { w, h, px: [back[2], back[1], back[0], 255].repeat((w * h) as usize) }
    }

    fn mix(&mut self, x: i32, y: i32, c: Rgb, a: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a <= 0.0 { return; }
        let at = ((y * self.w + x) * 4) as usize;
        for (p, c) in self.px[at..at + 3].iter_mut().zip([c[2], c[1], c[0]]) { *p = (*p as f32 + (c as f32 - *p as f32) * a.min(1.0)).round() as u8; }
    }

    pub fn fill(&mut self, r: Rect, c: Rgb) { for y in r.top..r.bottom { for x in r.left..r.right { self.mix(x, y, c, 1.0); } } }

    /// Kotak bersudut bulat dengan tepi halus.
    pub fn round(&mut self, r: Rect, radius: f32, c: Rgb) {
        let (cx, cy) = ((r.left + r.right) as f32 / 2.0, (r.top + r.bottom) as f32 / 2.0);
        let (hx, hy) = ((r.right - r.left) as f32 / 2.0 - radius, (r.bottom - r.top) as f32 / 2.0 - radius);
        for y in r.top..r.bottom { for x in r.left..r.right {
            let (dx, dy) = (((x as f32 + 0.5 - cx).abs() - hx).max(0.0), ((y as f32 + 0.5 - cy).abs() - hy).max(0.0));
            self.mix(x, y, c, radius + 0.5 - dx.hypot(dy));
        } }
    }

    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), thick: f32, c: Rgb) {
        let ((dx, dy), half) = ((b.0 - a.0, b.1 - a.1), thick / 2.0);
        let len = (dx * dx + dy * dy).max(0.001);
        let reach = |p: f32, q: f32| ((p.min(q) - half - 1.0).floor() as i32, (p.max(q) + half + 1.0).ceil() as i32);
        let ((x0, x1), (y0, y1)) = (reach(a.0, b.0), reach(a.1, b.1));
        for y in y0..=y1 { for x in x0..=x1 {
            let (px, py) = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
            let t = ((px * dx + py * dy) / len).clamp(0.0, 1.0);
            self.mix(x, y, c, half + 0.5 - (px - t * dx).hypot(py - t * dy));
        } }
    }
}

/// Satu huruf sistem dalam satu ukuran. Tanpa huruf, tulisannya kosong tapi tombolnya tetap ada.
pub struct Type { font: Option<FontVec>, size: f32 }

impl Type {
    pub fn new(bold: bool, px: f32) -> Self {
        let font = font::find(bold).and_then(|f| {
            let mut made = FontVec::try_from_vec_and_index(std::fs::read(&f.file).ok()?, f.index).ok()?;
            if f.weight > 0.0 { made.set_variation(b"wght", f.weight); }
            Some(made)
        });
        // `PxScale` mengukur tinggi baris, sedangkan ukuran huruf biasanya mengukur kotak em.
        let size = font.as_ref().map_or(px, |f| f.units_per_em().map_or(px, |em| px * f.height_unscaled() / em));
        Self { font, size }
    }

    pub fn width(&self, s: &str) -> i32 {
        let Some(f) = &self.font else { return 0 };
        let f = f.as_scaled(PxScale::from(self.size));
        s.chars().map(|c| f.h_advance(f.glyph_id(c))).sum::<f32>().ceil() as i32
    }

    /// Di tengah tinggi `line`, dan dipotong dengan titik-titik bila tidak muat.
    pub fn write(&self, to: &mut Canvas, s: &str, x: i32, line: Rect, c: Rgb) {
        let Some(font) = &self.font else { return };
        let room = line.right - x;
        if room <= 0 || s.is_empty() { return; }
        let mut s = s.to_string();
        if self.width(&s) > room {
            while !s.is_empty() && self.width(&s) + self.width("…") > room { s.pop(); }
            s.push('…');
        }
        let f = font.as_scaled(PxScale::from(self.size));
        let base = ((line.top + line.bottom) as f32 + f.ascent() + f.descent()) / 2.0;
        let mut at = x as f32;
        for ch in s.chars() {
            let id = f.glyph_id(ch);
            let glyph = id.with_scale_and_position(self.size, ab_glyph::point(at, base.round()));
            at += f.h_advance(id);
            if let Some(o) = font.outline_glyph(glyph) {
                let b = o.px_bounds();
                o.draw(|gx, gy, a| { let px = b.min.x as i32 + gx as i32; if px < line.right { to.mix(px, b.min.y as i32 + gy as i32, c, a); } });
            }
        }
    }
}
