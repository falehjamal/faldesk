//! Layar buatan yang selalu sama, supaya hasil ukur bisa dibandingkan.
use crate::capture::Grab;
use crate::gpu::Gpu;
use anyhow::Result;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::core::w;

pub const SIZE: (u32, u32) = (1920, 1080);
const TALL: u32 = SIZE.1 * 3;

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
pub struct Synth { tall: ID3D11Texture2D, shown: ID3D11Texture2D, start: Instant, active: Duration, at: Option<u32> }

impl Synth {
    pub fn open(active: Duration) -> Result<(Gpu, Self)> {
        // Satu awal per proses: sambungan ulang melanjutkan, bukan mengulang.
        let gpu = Gpu::new(None)?;
        let tall = gpu.upload_bgra(SIZE.0, TALL, &page(TALL))?;
        let shown = gpu.texture(SIZE.0, SIZE.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET)?;
        Ok((gpu, Self { tall, shown, start: *START.get_or_init(Instant::now), active, at: None }))
    }

    /// Kapan guliran dimulai; `None` bila belum pernah dibuka.
    pub fn started() -> Option<Instant> { START.get().copied() }

    pub fn texture(&self) -> &ID3D11Texture2D { &self.shown }

    /// Posisi gulir pada saat `t`: 6 piksel tiap 1/60 detik, bolak-balik.
    pub fn scroll_at(t: Duration) -> u32 {
        let (span, p) = (TALL - SIZE.1, (t.as_millis() as u32 * 60 / 1000) * 6);
        if p / span % 2 == 0 { p % span } else { span - p % span }
    }

    pub fn grab(&mut self, gpu: &Gpu, timeout: Duration) -> Grab {
        let end = Instant::now() + timeout;
        loop {
            let pos = Self::scroll_at(self.start.elapsed().min(self.active));
            if self.at != Some(pos) {
                let b = D3D11_BOX { left: 0, top: pos, front: 0, right: SIZE.0, bottom: pos + SIZE.1, back: 1 };
                unsafe { gpu.ctx.CopySubresourceRegion(&self.shown, 0, 0, 0, 0, &self.tall, 0, Some(&b)) };
                self.at = Some(pos);
                return Grab::New;
            }
            if Instant::now() >= end { return Grab::Same; }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
