//! Video di Android: MediaCodec mendekode H.264 di GPU langsung ke `Surface`
//! milik jendela sesi, tanpa pikselnya pernah lewat sini.
use crate::h264;
use anyhow::{Context, Result, bail, ensure};
use ndk::media::media_codec::{DequeuedInputBufferResult, DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection};
use ndk::media::media_format::MediaFormat;
use ndk::native_window::NativeWindow;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Cukup untuk keyframe 4K yang tajam; bawaan sebagian HP terlalu kecil.
const MAX_FRAME: i32 = 4 * 1024 * 1024;

/// Decoder dan layarnya. Boleh dipakai dari thread mana pun: layar datang dan
/// pergi dari thread antarmuka, frame dari thread sesi.
#[derive(Default)]
pub struct Player(Mutex<State>);

#[derive(Default)]
struct State {
    // Urutan ini penting: decoder dilepas sebelum layarnya.
    codec: Option<MediaCodec>,
    window: Option<NativeWindow>,
    parameters: h264::Parameters,
    size: (u32, u32),
    /// Yang sudah masuk tapi belum keluar, dan kapan terakhir masuk.
    inside: usize,
    fed: Option<Instant>,
    shown: u64,
}

// SAFETY: AMediaCodec boleh dipakai dari thread mana pun asal bergantian, dan
// itu dijaga `Mutex` di `Player`.
unsafe impl Send for State {}

impl Player {
    /// Setelah kembali, layar lama tidak disentuh lagi, jadi boleh dihancurkan.
    /// Layar baru butuh keyframe.
    pub fn set_window(&self, window: Option<NativeWindow>) {
        let mut s = self.0.lock().unwrap();
        s.reset();
        s.window = window;
    }

    pub fn set_size(&self, width: u32, height: u32) {
        let mut s = self.0.lock().unwrap();
        if s.size != (width, height) { s.reset(); s.size = (width, height); }
    }

    /// Memasukkan satu frame. Galat berarti decoder butuh keyframe baru.
    pub fn show(&self, annexb: &[u8], ts_us: u64) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        // Tanpa layar, misalnya aplikasi di latar belakang, frame dibuang saja.
        if s.window.is_none() { return Ok(()); }
        s.feed(annexb, ts_us).inspect_err(|_| s.reset())
    }

    /// Menampilkan yang sudah selesai didekode. `true` bila masih ada yang
    /// ditunggu, jadi perlu dipanggil lagi sebentar lagi.
    pub fn drain(&self) -> Result<bool> {
        let mut s = self.0.lock().unwrap();
        s.drain().inspect_err(|_| s.reset())
    }

    /// Jumlah gambar yang sudah dikirim ke layar.
    pub fn shown(&self) -> u64 { self.0.lock().unwrap().shown }
}

impl State {
    fn reset(&mut self) {
        if let Some(c) = self.codec.take() { let _ = c.stop(); }
        self.parameters = Default::default();
        (self.inside, self.fed) = (0, None);
    }

    fn feed(&mut self, annexb: &[u8], ts_us: u64) -> Result<()> {
        let f = h264::split(annexb);
        let old = self.parameters.sps.clone();
        self.parameters.update(&f);
        ensure!(self.parameters.complete(), "menunggu keyframe");
        // PPS baru cukup ikut di aliran; SPS baru bisa mengubah ukuran gambar.
        if self.codec.is_none() || old != self.parameters.sps { self.open()?; }
        for _ in 0..20 {
            let codec = self.codec.as_ref().context("decoder belum siap")?;
            if let DequeuedInputBufferResult::Buffer(mut b) = codec.dequeue_input_buffer(Duration::from_millis(5)).context("antrean decoder")? {
                let room = b.buffer_mut();
                ensure!(annexb.len() <= room.len(), "frame {} byte tidak muat di decoder", annexb.len());
                for (to, from) in room.iter_mut().zip(annexb) { to.write(*from); }
                codec.queue_input_buffer(b, 0, annexb.len(), ts_us, 0).context("mengisi decoder")?;
                self.inside += 1;
                self.fed = Some(Instant::now());
                return Ok(());
            }
            // Penuh: keluarkan dulu yang sudah jadi.
            self.drain()?;
        }
        bail!("decoder macet")
    }

    fn open(&mut self) -> Result<()> {
        if let Some(c) = self.codec.take() { let _ = c.stop(); }
        self.inside = 0;
        let window = self.window.as_ref().context("belum ada layar")?;
        let with_start = |unit: &[u8]| [&[0, 0, 0, 1], unit].concat();
        let mut f = MediaFormat::new();
        f.set_str("mime", "video/avc");
        f.set_i32("width", self.size.0 as i32);
        f.set_i32("height", self.size.1 as i32);
        f.set_i32("max-input-size", MAX_FRAME);
        f.set_buffer("csd-0", &with_start(&self.parameters.sps));
        f.set_buffer("csd-1", &with_start(&self.parameters.pps));
        // Android 11 ke atas; versi lama mengabaikannya.
        f.set_i32("low-latency", 1);
        f.set_i32("priority", 0);
        let codec = MediaCodec::from_decoder_type("video/avc").context("HP ini tidak punya decoder H.264")?;
        codec.configure(&f, Some(window), MediaCodecDirection::Decoder).context("menyiapkan decoder")?;
        codec.start().context("memulai decoder")?;
        tracing::info!("decoder siap untuk {}x{}", self.size.0, self.size.1);
        self.codec = Some(codec);
        Ok(())
    }

    fn drain(&mut self) -> Result<bool> {
        let Some(codec) = &self.codec else { return Ok(false) };
        let mut ready = None;
        loop {
            match codec.dequeue_output_buffer(Duration::ZERO).context("mengambil gambar")? {
                DequeuedOutputBufferInfoResult::Buffer(b) => {
                    self.inside = self.inside.saturating_sub(1);
                    // Hanya yang terbaru yang ditampilkan bila beberapa selesai bersamaan.
                    if let Some(late) = ready.replace(b) { codec.release_output_buffer(late, false)?; }
                }
                DequeuedOutputBufferInfoResult::TryAgainLater => break,
                DequeuedOutputBufferInfoResult::OutputFormatChanged => tracing::debug!("format gambar: {}", codec.output_format()),
                DequeuedOutputBufferInfoResult::OutputBuffersChanged => {}
            }
        }
        if let Some(b) = ready {
            codec.release_output_buffer(b, true).context("menampilkan gambar")?;
            self.shown += 1;
            if self.shown == 1 { tracing::info!("gambar pertama tampil"); }
        }
        // Decoder yang menahan gambar tidak ditunggu selamanya.
        Ok(self.inside > 0 && self.fed.is_some_and(|t| t.elapsed() < Duration::from_secs(1)))
    }
}
