//! Ikon tombol. Windows punya font ikon Fluent; di sistem lain digambar sendiri
//! dengan garis setebal dan sebentuk itu.
use super::theme::icon;
use eframe::egui::{Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, vec2};
use std::f32::consts::TAU;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon { Copy, Check, Refresh, Gear, Pc, Go, Close, File }

impl Icon {
    const fn glyph(self) -> &'static str {
        match self {
            Self::Copy => "\u{E8C8}", Self::Check => "\u{E73E}", Self::Refresh => "\u{E72C}", Self::Gear => "\u{E713}",
            Self::Pc => "\u{E7F4}", Self::Go => "\u{E76C}", Self::Close => "\u{E711}", Self::File => "\u{E898}",
        }
    }
}

/// `RF_ICONS` memaksa ikon gambar di Windows, untuk memeriksa tampilan Mac.
fn drawn() -> bool {
    // Windows 7 belum punya huruf ikon itu.
    #[cfg(all(windows, soft))]
    {
        static MISSING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *MISSING.get_or_init(|| !["SegoeIcons.ttf", "segmdl2.ttf"].iter().any(|f| std::path::Path::new(r"C:\Windows\Fonts").join(f).exists())) { return true; }
    }
    cfg!(not(windows)) || (cfg!(debug_assertions) && std::env::var_os("RF_ICONS").is_some())
}

pub fn draw(p: &Painter, at: Pos2, size: f32, which: Icon, color: Color32) {
    if !drawn() { p.text(at, Align2::CENTER_CENTER, which.glyph(), icon(size), color); return; }
    let pen = Stroke::new((size / 14.0).max(1.0), color);
    let v = |x: f32, y: f32| at + vec2(x, y) * size;
    let boxed = |x: f32, y: f32, w: f32, h: f32, r: f32| { p.rect_stroke(Rect::from_min_size(v(x, y), vec2(w, h) * size), r * size, pen, StrokeKind::Middle); };
    let line = |points: Vec<Pos2>| { p.add(Shape::line(points, pen)); };
    let arc = |r: f32, from: f32, to: f32| (0..=28).map(|i| at + Vec2::angled((from + (to - from) * i as f32 / 28.0) * TAU) * r * size).collect::<Vec<_>>();
    match which {
        Icon::Copy => {
            boxed(-0.18, -0.46, 0.58, 0.70, 0.12);
            line(vec![v(-0.18, -0.24), v(-0.30, -0.24), v(-0.38, -0.16), v(-0.38, 0.36), v(-0.28, 0.46), v(0.10, 0.46), v(0.18, 0.38), v(0.18, 0.24)]);
        }
        Icon::Check => line(vec![v(-0.42, 0.02), v(-0.14, 0.30), v(0.42, -0.28)]),
        Icon::Refresh => {
            line(arc(0.42, 0.0, 0.86));
            line(vec![v(0.42, -0.46), v(0.40, -0.18), v(0.12, -0.18)]);
        }
        Icon::Gear => {
            p.circle_stroke(at, 0.16 * size, pen);
            let teeth = (0..=64).map(|i| {
                // Delapan gigi: jari-jari naik turun dengan tepi yang landai.
                let t = i as f32 / 64.0;
                let r = 0.40 + 0.075 * ((t * 8.0 * TAU).cos() * 2.2).clamp(-1.0, 1.0);
                at + Vec2::angled(t * TAU) * r * size
            });
            line(teeth.collect());
        }
        Icon::Pc => {
            boxed(-0.48, -0.42, 0.96, 0.68, 0.09);
            line(vec![v(-0.12, 0.26), v(-0.12, 0.44)]);
            line(vec![v(0.12, 0.26), v(0.12, 0.44)]);
            line(vec![v(-0.24, 0.44), v(0.24, 0.44)]);
        }
        Icon::Go => line(vec![v(-0.20, -0.42), v(0.22, 0.0), v(-0.20, 0.42)]),
        Icon::File => {
            line(vec![v(0.0, 0.20), v(0.0, -0.44)]);
            line(vec![v(-0.24, -0.20), v(0.0, -0.44), v(0.24, -0.20)]);
            line(vec![v(-0.40, 0.44), v(0.40, 0.44)]);
        }
        Icon::Close => { line(vec![v(-0.36, -0.36), v(0.36, 0.36)]); line(vec![v(0.36, -0.36), v(-0.36, 0.36)]); }
    }
}
