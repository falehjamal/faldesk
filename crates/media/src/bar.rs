//! Bagian jendela sesi yang sama di semua sistem: status, ukuran video, letak.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// Ukuran video host, dibagi antar thread untuk memetakan mouse.
#[derive(Clone, Default)]
pub struct VideoSize(Arc<AtomicU64>);

impl VideoSize {
    pub fn set(&self, w: u32, h: u32) { self.0.store((w as u64) << 32 | h as u64, Relaxed); }
    pub fn get(&self) -> (u32, u32) { let v = self.0.load(Relaxed); ((v >> 32) as u32, v as u32) }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone { Good, Warn }

// Di macOS nama sudah ada di judul jendela.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct Info { pub name: String, pub status: String, pub tone: Tone, pub view_only: bool }

/// Yang ditampilkan jendela sesi. Boleh diubah dari thread mana pun, lalu
/// `Window::refresh`.
#[derive(Clone)]
pub struct Bar(pub(crate) Arc<Mutex<Info>>);

impl Bar {
    pub fn new(name: &str) -> Self { Self(Arc::new(Mutex::new(Info { name: name.into(), status: String::new(), tone: Tone::Good, view_only: false }))) }
    pub fn set(&self, status: &str, tone: Tone) { let mut i = self.0.lock().unwrap(); (i.status, i.tone) = (status.into(), tone); }
    pub fn set_view_only(&self, on: bool) { self.0.lock().unwrap().view_only = on; }
}

/// Persegi terbesar berasio `video` yang muat di tengah `window`:
/// kiri, atas, kanan, bawah.
pub fn fit(video: (u32, u32), window: (u32, u32)) -> [i32; 4] {
    let (vw, vh, ww, wh) = (video.0.max(1) as u64, video.1.max(1) as u64, window.0 as u64, window.1 as u64);
    let (w, h) = if ww * vh <= wh * vw { (ww, ww * vh / vw) } else { (wh * vw / vh, wh) };
    let (x, y) = ((ww - w) / 2, (wh - h) / 2);
    [x as i32, y as i32, (x + w) as i32, (y + h) as i32]
}

/// Titik di jendela menjadi posisi 0..=65535 di layar host.
pub fn to_host(video: (u32, u32), window: (u32, u32), x: i32, y: i32) -> Option<(u16, u16)> {
    if video.0 == 0 { return None; }
    let [l, t, r, b] = fit(video, window);
    Some((scale(x, l, r), scale(y, t, b)))
}

fn scale(p: i32, lo: i32, hi: i32) -> u16 {
    let span = (hi - lo - 1).max(1);
    ((p - lo).clamp(0, span) as i64 * 65535 / span as i64) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_aspect() {
        assert_eq!(fit((1920, 1080), (1920, 1080)), [0, 0, 1920, 1080]);
        assert_eq!(fit((1920, 1080), (1000, 1000)), [0, 219, 1000, 781]);
        assert_eq!(fit((1000, 1000), (2000, 1000)), [500, 0, 1500, 1000]);
    }

    #[test]
    fn mouse_reaches_every_edge_and_never_leaves_the_video() {
        let at = |x, y| to_host((800, 800), (1000, 800), x, y).unwrap();
        assert_eq!((at(100, 0), at(899, 799)), ((0, 0), (65535, 65535)));
        assert_eq!((at(-50, -9), at(5000, 5000)), ((0, 0), (65535, 65535)));
        assert_eq!(to_host((0, 0), (1000, 800), 5, 5), None);
    }
}
