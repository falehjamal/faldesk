//! Bagian jendela sesi yang sama di semua sistem: status, ukuran video, letak.
use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// Ukuran video host, dibagi antar thread untuk memetakan mouse.
#[derive(Clone, Default)]
pub struct VideoSize(Arc<AtomicU64>);

impl VideoSize {
    pub fn set(&self, w: u32, h: u32) { self.0.store((w as u64) << 32 | h as u64, Relaxed); }
    pub fn get(&self) -> (u32, u32) { let v = self.0.load(Relaxed); ((v >> 32) as u32, v as u32) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone { Good, Warn }

/// Permintaan transfer file dari jendela sesi.
#[derive(Debug, Clone)]
pub enum Wish {
    Send(Vec<PathBuf>),
    /// Seperti `Send`, untuk Android: filenya sudah terbuka, dan letaknya tidak diketahui.
    Give(Vec<(String, Arc<File>)>),
    /// Orang yang mengendalikan memilihnya di layar PC tujuan.
    Fetch { folder: bool },
    /// Tunjukkan kiriman terakhir di layar PC tujuan.
    Reveal,
}

/// Dua jalur yang bisa berjalan bersamaan, dilihat dari pengendali.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane { Send = 0, Get = 1 }
pub const LANES: [Lane; 2] = [Lane::Send, Lane::Get];

/// Tombol di samping kabar transfer. `Accept` dan `Refuse` menjawab tawaran dari PC tujuan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act { Stop, Show, Accept, Refuse }

/// Klik yang bukan input untuk PC tujuan.
#[derive(Debug, Clone)]
pub enum Click { Wish(Wish), Act(Lane, Act), /** Jendelanya mulai atau berhenti dipakai. */ Front(bool), /** Menghitamkan monitor PC tujuan, atau menampilkannya lagi. */ Dark(bool), /** Mendahulukan transfer file daripada layar, atau tidak lagi. */ Rush(bool) }

/// Kabar satu jalur transfer. `brief`: versi pendeknya, bila tempatnya sempit atau
/// kedua jalurnya sibuk. `part`: 0 sampai 1 selama berjalan.
#[derive(Debug, Clone, PartialEq)]
pub struct Moving { pub text: String, pub brief: String, pub tone: Tone, pub part: Option<f32>, pub acts: &'static [Act] }

pub type Moves = [Option<Moving>; 2];

/// Pilihan di menu File yang mendahulukan transfer daripada layar.
pub const RUSH: &str = "Prioritaskan transfer file";

/// Kabar kedua jalur dalam satu baris, untuk tampilan yang hanya punya satu.
pub fn summary(m: &Moves) -> String {
    match m { [Some(a), Some(b)] => format!("{}   {}", a.brief, b.brief), [Some(a), None] | [None, Some(a)] => a.text.clone(), _ => String::new() }
}

pub fn offers(m: &Moves, a: Act) -> bool { m.iter().flatten().any(|m| m.acts.contains(&a)) }

// Di macOS nama sudah ada di judul jendela, dan Android punya tampilan sendiri.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct Info { pub name: String, pub status: String, pub tone: Tone, pub view_only: bool, pub files: bool, pub dark: Option<bool>, pub rush: Option<bool>, pub moving: Moves }

/// Yang ditampilkan jendela sesi. Boleh diubah dari thread mana pun, lalu
/// `Window::refresh`.
#[derive(Clone)]
pub struct Bar(pub(crate) Arc<Mutex<Info>>);

impl Bar {
    pub fn new(name: &str) -> Self { Self(Arc::new(Mutex::new(Info { name: name.into(), status: String::new(), tone: Tone::Good, view_only: false, files: false, dark: None, rush: None, moving: [None, None] }))) }
    pub fn set(&self, status: &str, tone: Tone) { let mut i = self.0.lock().unwrap(); (i.status, i.tone) = (status.into(), tone); }
    /// `files`: PC tujuan mengenal transfer file; `dark`: monitornya sedang hitam atau tidak, `None` bila tidak bisa.
    pub fn set_access(&self, input: bool, files: bool, dark: Option<bool>) { let mut i = self.0.lock().unwrap(); (i.view_only, i.files, i.dark) = (!input, input && files, dark); }
    /// File didahulukan atau tidak; `None` bila PC tujuan belum mengenalnya.
    pub fn set_rush(&self, on: Option<bool>) { self.0.lock().unwrap().rush = on; }
    pub fn set_moving(&self, l: Lane, m: Option<Moving>) { self.0.lock().unwrap().moving[l as usize] = m; }
}

/// Persegi terbesar berasio `video` yang muat di tengah `window`:
/// kiri, atas, kanan, bawah.
pub fn fit(video: (u32, u32), window: (u32, u32)) -> [i32; 4] {
    let (vw, vh, ww, wh) = (video.0.max(1) as u64, video.1.max(1) as u64, window.0 as u64, window.1 as u64);
    let (w, h) = if ww * vh <= wh * vw { (ww, ww * vh / vw) } else { (wh * vw / vh, wh) };
    let (x, y) = ((ww - w) / 2, (wh - h) / 2);
    [x as i32, y as i32, (x + w) as i32, (y + h) as i32]
}

/// Ukuran gambar yang dikirim untuk satu layar Mac: HD, tapi tidak pernah lebih
/// kasar dari ukuran tampilannya. Piksel Retina selebihnya hanya memboroskan
/// jaringan dan RAM. Encoder menerima paling besar 4096x2304.
pub fn picture(points: (u32, u32), pixels: (u32, u32)) -> (u32, u32) {
    let (w, h) = (pixels.0.max(2) as f64, pixels.1.max(2) as f64);
    let hd = (1920.0 / w).min(1200.0 / h);
    let k = hd.max(points.0 as f64 / w).min(4096.0 / w).min(2304.0 / h).min(1.0);
    // Warna 4:2:0 butuh ukuran genap.
    let even = |v: f64| ((v * k).round() as u32 & !1).max(2);
    (even(w), even(h))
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
    fn mac_screens_are_sent_in_hd_and_never_blurry() {
        assert_eq!(picture((1920, 1080), (1920, 1080)), (1920, 1080));
        assert_eq!(picture((1440, 900), (2880, 1800)), (1920, 1200), "MacBook Air");
        assert_eq!(picture((1512, 982), (3024, 1964)), (1848, 1200), "MacBook Pro 14");
        assert_eq!(picture((2560, 1440), (5120, 2880)), (2560, 1440), "iMac 5K");
        assert_eq!(picture((3440, 1440), (3440, 1440)), (3440, 1440));
        assert_eq!(picture((5120, 1440), (5120, 1440)), (4096, 1152), "lebih lebar dari kemampuan encoder");
    }

    #[test]
    fn mouse_reaches_every_edge_and_never_leaves_the_video() {
        let at = |x, y| to_host((800, 800), (1000, 800), x, y).unwrap();
        assert_eq!((at(100, 0), at(899, 799)), ((0, 0), (65535, 65535)));
        assert_eq!((at(-50, -9), at(5000, 5000)), ((0, 0), (65535, 65535)));
        assert_eq!(to_host((0, 0), (1000, 800), 5, 5), None);
    }
}
