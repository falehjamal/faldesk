use crate::convert::{Converter, Direction, rect};
use crate::decoder::{Decoder, Picture};
use crate::encoder::{Encoded, Encoder};
use crate::gpu::Gpu;
use crate::{NV12, RENDER_TARGET, Texture};
use anyhow::Result;
use rf_proto::quality::{Quality, retry};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::{D3D11_BOX, ID3D11DeviceContext};

/// Untuk encoder tanpa kendali QP: lama penajaman setelah layar diam.
const SHARPEN: Duration = Duration::from_secs(3);
/// Di atas laju ini seluruh layar bisa ditajamkan sekaligus.
const FAST: u32 = 5_000_000;
/// QP pita yang ditajamkan; sekitar 40 dB, sulit dibedakan dari aslinya.
const BAND_QP: u32 = 28;
/// Lama kirim satu pita. Gerakan baru menunggu paling lama selama ini.
const BAND_SECS: f64 = 0.35;

/// Dari tekstur layar menjadi frame H.264 yang ukurannya sesuai jaringan.
pub struct Pipeline {
    ctx: ID3D11DeviceContext,
    conv: Converter,
    source: Texture,
    ring: Vec<Texture>,
    at: usize,
    enc: Encoder,
    quality: Quality,
    moved: Instant,
    size: (u32, u32),
    gpu: Gpu,
    bands: Option<Bands>,
}

/// Penajaman per pita. Encoder diberi gambar yang persis sama dengan yang
/// sudah dilihat viewer, kecuali satu pita berisi gambar asli. Bagian yang sama
/// tidak memakan bit, jadi seluruh jatah dipakai pita itu, di GPU merek apa pun.
struct Bands { dec: Decoder, seen: Option<Picture>, done: u32, bytes_per_row: f64 }

impl Bands {
    fn follow(&mut self, frames: &[Encoded], ts_us: u64) -> Result<()> {
        for f in frames { if let Some(p) = self.dec.decode(&f.data, ts_us)?.into_iter().last() { self.seen = Some(p); } }
        Ok(())
    }
}

impl Pipeline {
    pub fn new(gpu: &Gpu, (w, h): (u32, u32), bps: u32) -> Result<Self> {
        // Warna 4:2:0 butuh ukuran genap.
        let size = (w & !1, h & !1);
        let tex = || gpu.texture(size.0, size.1, NV12, RENDER_TARGET);
        Ok(Self {
            conv: Converter::new(gpu, size, size, Direction::RgbToYuv)?, enc: Encoder::new(gpu, size, bps)?,
            source: tex()?, ring: (0..3).map(|_| tex()).collect::<Result<_>>()?, at: 0,
            quality: Quality::default(), moved: Instant::now(), size, ctx: gpu.ctx.clone(), gpu: gpu.clone(), bands: None,
        })
    }

    pub fn size(&self) -> (u32, u32) { self.size }

    pub fn describe(&self) -> String {
        format!("{}, kualitas diatur {}", if self.enc.hardware { "GPU" } else { "software" }, if self.enc.qp_control { "per frame" } else { "encoder" })
    }

    pub fn fps(&self, bps: u32) -> u32 { if self.enc.qp_control { self.quality.fps(bps) } else { rf_proto::rate::fps_for(bps) } }

    /// Tidak ada lagi detail yang perlu ditambahkan untuk layar yang diam.
    pub fn sharp(&self) -> bool {
        if !self.enc.qp_control { return self.moved.elapsed() > SHARPEN; }
        self.quality.sharp() || self.bands.as_ref().is_some_and(|b| b.done >= self.size.1)
    }

    pub fn encode(&mut self, src: &Texture, ts_us: u64, key: bool, bps: u32, fps: u32, moving: bool) -> Result<Vec<Encoded>> {
        let (area, moving) = (rect(self.size.0, self.size.1), moving || key);
        self.conv.run(src, 0, area, &self.source, area)?;
        self.at = (self.at + 1) % self.ring.len();
        if moving { self.moved = Instant::now(); }
        if !self.enc.qp_control {
            self.enc.set_rate(bps, fps);
            self.copy(&self.source, 0, 0, self.size.1);
            return self.enc.encode(&self.ring[self.at], ts_us, key);
        }
        if bps >= FAST { self.bands = None; }
        if !moving { if let Some(out) = self.band(ts_us, bps)? { return Ok(out); } }

        self.copy(&self.source, 0, 0, self.size.1);
        let mut qp = self.quality.next(moving);
        let mut out = self.shoot(ts_us, qp, key)?;
        for i in 1..=3 {
            let Some(higher) = retry(qp, size_of_all(&out), bps) else { break };
            // Encoder sudah memakai frame yang dibuang ini sebagai acuan, jadi
            // penggantinya harus keyframe agar viewer tidak ikut membutuhkannya.
            qp = higher;
            out = self.shoot(ts_us + i, qp, true)?;
        }
        if !out.is_empty() { self.quality.observe(qp, size_of_all(&out), bps, fps, moving); }
        // Decoder bayangan hanya bisa mulai mengikuti dari keyframe.
        if bps < FAST && out.iter().any(|e| e.key) {
            self.bands = Some(Bands { dec: Decoder::new(&self.gpu)?, seen: None, done: 0, bytes_per_row: 210.0 });
        }
        if let Some(b) = &mut self.bands {
            b.follow(&out, ts_us)?;
            if moving { b.done = 0; }
        }
        Ok(out)
    }

    /// Menajamkan pita berikutnya; `None` bila cara ini sedang tidak tersedia.
    fn band(&mut self, ts_us: u64, bps: u32) -> Result<Option<Vec<Encoded>>> {
        let Some(mut b) = self.bands.take() else { return Ok(None) };
        let (Some(seen), true) = (&b.seen, b.done < self.size.1) else { self.bands = Some(b); return Ok(None) };
        // Kelipatan 16, ukuran blok H.264, supaya tetangganya tidak ikut berubah.
        let rows = ((bps as f64 / 8.0 * BAND_SECS / b.bytes_per_row) as u32 / 16 * 16).clamp(32, self.size.1.next_multiple_of(16));
        let end = (b.done + rows).min(self.size.1);
        self.copy(&seen.texture, seen.slice, 0, self.size.1);
        self.copy(&self.source, 0, b.done, end);
        let out = self.shoot(ts_us, BAND_QP, false)?;
        b.follow(&out, ts_us)?;
        // Bagian kosong membuat taksiran turun; dibatasi agar pita berikutnya tidak melonjak.
        let measured = size_of_all(&out) as f64 / (end - b.done) as f64;
        b.bytes_per_row = measured.clamp(b.bytes_per_row / 2.0, b.bytes_per_row * 4.0).max(5.0);
        b.done = end;
        if end == self.size.1 { self.quality.settle(BAND_QP); }
        self.bands = Some(b);
        Ok(Some(out))
    }

    fn shoot(&mut self, ts_us: u64, qp: u32, key: bool) -> Result<Vec<Encoded>> {
        self.enc.set_qp(qp);
        let out = self.enc.encode(&self.ring[self.at], ts_us, key)?;
        tracing::trace!(qp, key, bytes = size_of_all(&out), "frame");
        Ok(out)
    }

    /// Menyalin baris `from..to` ke masukan encoder.
    fn copy(&self, src: &Texture, slice: u32, from: u32, to: u32) {
        let b = D3D11_BOX { left: 0, top: from, front: 0, right: self.size.0, bottom: to, back: 1 };
        unsafe { self.ctx.CopySubresourceRegion(&self.ring[self.at], 0, 0, from, 0, src, slice, Some(&b)) };
    }
}

fn size_of_all(frames: &[Encoded]) -> usize { frames.iter().map(|e| e.data.len()).sum() }
