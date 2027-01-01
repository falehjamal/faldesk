//! Layar buatan yang selalu sama, supaya hasil ukur bisa dibandingkan.
use crate::Texture;
use crate::capture::Grab;
use crate::gpu::Gpu;
use anyhow::Result;
use paper::Paper;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub use text::page;

pub const SIZE: (u32, u32) = (1920, 1080);
const TALL: u32 = SIZE.1 * 3;

/// Isi layar setelah menggulung sejauh `scroll` piksel.
pub fn view(tall: &[u8], scroll: u32) -> &[u8] {
    let row = (SIZE.0 * 4) as usize;
    &tall[scroll as usize * row..(scroll + SIZE.1) as usize * row]
}

/// Ketajaman luma dalam dB; di atas ~35 teks sulit dibedakan dari aslinya.
pub fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let luma = |p: &[u8]| 0.0722 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.2126 * p[2] as f64;
    let se: f64 = a.chunks(4).zip(b.chunks(4)).map(|(a, b)| (luma(a) - luma(b)).powi(2)).sum();
    10.0 * (255.0f64.powi(2) / (se / (a.len() / 4) as f64).max(1e-9)).log10()
}

static START: OnceLock<Instant> = OnceLock::new();

/// Menggulung selama `active`, lalu diam.
pub struct Synth { paper: Paper, start: Instant, active: Duration, at: Option<u32> }

impl Synth {
    pub fn open(active: Duration) -> Result<(Gpu, Self)> {
        // Satu awal per proses: sambungan ulang melanjutkan, bukan mengulang.
        let (gpu, paper) = Paper::open(page(TALL))?;
        Ok((gpu, Self { paper, start: *START.get_or_init(Instant::now), active, at: None }))
    }

    /// Kapan guliran dimulai; `None` bila belum pernah dibuka.
    pub fn started() -> Option<Instant> { START.get().copied() }

    pub fn texture(&self) -> &Texture { self.paper.shown() }

    /// Posisi gulir pada saat `t`: 6 piksel tiap 1/60 detik, bolak-balik.
    pub fn scroll_at(t: Duration) -> u32 {
        let (span, p) = (TALL - SIZE.1, (t.as_millis() as u32 * 60 / 1000) * 6);
        if p / span % 2 == 0 { p % span } else { span - p % span }
    }

    pub fn grab(&mut self, gpu: &Gpu, timeout: Duration) -> Result<Grab> {
        let end = Instant::now() + timeout;
        loop {
            let pos = Self::scroll_at(self.start.elapsed().min(self.active));
            if self.at != Some(pos) {
                self.paper.scroll(gpu, pos)?;
                self.at = Some(pos);
                return Ok(Grab::New);
            }
            if Instant::now() >= end { return Ok(Grab::Same); }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Dokumen panjangnya, dan potongan yang sedang terlihat.
#[cfg(all(windows, not(soft)))]
mod paper {
    use super::{SIZE, TALL};
    use crate::gpu::Gpu;
    use anyhow::Result;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

    pub struct Paper { tall: ID3D11Texture2D, shown: ID3D11Texture2D }

    impl Paper {
        pub fn open(page: Vec<u8>) -> Result<(Gpu, Self)> {
            let gpu = Gpu::new(None)?;
            let tall = gpu.upload_bgra(SIZE.0, TALL, &page)?;
            let shown = gpu.texture(SIZE.0, SIZE.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET)?;
            Ok((gpu, Self { tall, shown }))
        }

        pub fn scroll(&mut self, gpu: &Gpu, pos: u32) -> Result<()> {
            let b = D3D11_BOX { left: 0, top: pos, front: 0, right: SIZE.0, bottom: pos + SIZE.1, back: 1 };
            unsafe { gpu.ctx.CopySubresourceRegion(&self.shown, 0, 0, 0, 0, &self.tall, 0, Some(&b)) };
            Ok(())
        }

        pub fn shown(&self) -> &ID3D11Texture2D { &self.shown }
    }
}

#[cfg(soft)]
mod paper {
    use super::{SIZE, view};
    use crate::gpu::{Gpu, Texture};
    use anyhow::Result;

    pub struct Paper { tall: Vec<u8>, shown: Texture }

    impl Paper {
        pub fn open(tall: Vec<u8>) -> Result<(Gpu, Self)> { Ok((Gpu, Self { tall, shown: Texture::empty(SIZE) })) }
        pub fn scroll(&mut self, _: &Gpu, pos: u32) -> Result<()> { self.shown.px.get_mut().copy_from_slice(view(&self.tall, pos)); Ok(()) }
        pub fn shown(&self) -> &Texture { &self.shown }
    }
}

#[cfg(windows)]
mod text {
    use super::SIZE;
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::*;
    use windows::core::w;

    const WORDS: [&str; 24] = [
        "laporan", "penjualan", "bulan", "Desember", "menunjukkan", "kenaikan", "sebesar", "12,5%", "dibanding", "tahun", "lalu;", "stok",
        "gudang", "Surabaya", "perlu", "ditambah", "sebelum", "tanggal", "28/02", "karena", "permintaan", "pelanggan", "(ritel)", "meningkat.",
    ];

    /// Dokumen berisi teks sungguhan (Segoe UI, seukuran teks web), dalam BGRA.
    pub fn page(height: u32) -> Vec<u8> {
        let (w, len) = (SIZE.0, (SIZE.0 * height * 4) as usize);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(height as i32),
                biPlanes: 1, biBitCount: 32, ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let (dc, mut bits) = (CreateCompatibleDC(None), std::ptr::null_mut());
            let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).expect("bitmap uji");
            let font = CreateFontW(-15, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"));
            let old = (SelectObject(dc, bmp.into()), SelectObject(dc, font.into()));
            std::ptr::write_bytes(bits.cast::<u8>(), 255, len);
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x202020));
            let mut seed = 7u32;
            for y in (10..height.saturating_sub(20)).step_by(22) {
                let mut line = String::new();
                // Tiap baris beda panjang, dengan jeda paragraf, seperti dokumen biasa.
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let words = if seed >> 29 == 0 { 0 } else { 14 + (seed >> 16) % 14 };
                for _ in 0..words {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    line += WORDS[(seed >> 16) as usize % WORDS.len()];
                    line.push(' ');
                }
                let _ = TextOutW(dc, 60, y as i32, &line.encode_utf16().collect::<Vec<_>>());
            }
            let _ = GdiFlush();
            let mut px = std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec();
            SelectObject(dc, old.0);
            SelectObject(dc, old.1);
            let _ = (DeleteObject(bmp.into()), DeleteObject(font.into()), DeleteDC(dc));
            px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
            px
        }
    }
}

#[cfg(target_os = "macos")]
mod paper {
    use super::{SIZE, view};
    use crate::gpu::{Gpu, Texture, upload_gray};
    use anyhow::Result;

    pub struct Paper { tall: Vec<u8>, shown: Texture }

    impl Paper {
        pub fn open(tall: Vec<u8>) -> Result<(Gpu, Self)> { let shown = upload_gray(SIZE, view(&tall, 0))?; Ok((Gpu, Self { tall, shown })) }
        pub fn scroll(&mut self, _: &Gpu, pos: u32) -> Result<()> { self.shown = upload_gray(SIZE, view(&self.tall, pos))?; Ok(()) }
        pub fn shown(&self) -> &Texture { &self.shown }
    }
}

#[cfg(not(windows))]
mod text {
    use super::SIZE;

    /// Baris-baris berisi bentuk acak seukuran huruf, dalam BGRA: sama rumitnya
    /// bagi encoder dengan teks sungguhan.
    pub fn page(height: u32) -> Vec<u8> {
        let row = SIZE.0 as usize * 4;
        let mut px = vec![255u8; row * height as usize];
        let mut seed = 7u32;
        let mut next = || { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); seed >> 12 };
        for y in (10..height.saturating_sub(20) as usize).step_by(22) {
            for x in (60..60 + next() as usize % 1500).step_by(9) {
                // Kira-kira satu dari enam adalah spasi.
                if next() % 6 == 0 { continue; }
                for dy in 0..11 {
                    let bits = next();
                    for dx in 0..7 { if bits >> dx & 1 == 1 { let at = (y + dy) * row + (x + dx) * 4; px[at..at + 3].fill(32); } }
                }
            }
        }
        px
    }
}
