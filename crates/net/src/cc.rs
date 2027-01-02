//! Pengatur kemacetan QUIC untuk video. Cubic bawaan memangkas laju setiap ada
//! paket hilang, padahal di WiFi itu biasa. Laju sesungguhnya diatur
//! `RateController` berdasarkan delay; di sini hanya batas atas dan pacing.
use iroh::endpoint::{Controller, ControllerFactory, RttEstimator};
use std::any::Any;
use std::sync::{Arc, Mutex, Weak};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

const FLOOR: u64 = 256 * 1024;

/// Yang boleh berada di jalan. File punya jatah sendiri, jadi tidak pernah
/// menghabiskan jendela yang dibutuhkan video.
#[derive(Debug, Default)]
pub struct Budget {
    /// Bitrate target video, dalam bit per detik.
    pub video: AtomicU32,
    /// Byte video yang masih antre di host. Selama ada, file menunggu.
    pub backlog: AtomicU32,
    /// Byte transfer file yang boleh belum dikonfirmasi; nol bila tidak ada.
    pub files: AtomicU32,
}

/// Jatah semua sesi yang sedang berjalan. QUIC tidak memberi tahu sambungan mana yang
/// sedang dihitung, jadi jendelanya memakai jumlahnya; yang membatasi laju tiap sesi
/// adalah pengirimnya sendiri.
#[derive(Debug, Default)]
pub struct Pool(Mutex<Vec<Weak<Budget>>>);

impl Pool {
    /// Jatah untuk satu sesi, sampai semua pegangannya dilepas.
    pub fn open(&self) -> Arc<Budget> {
        let (b, mut all) = (Arc::new(Budget { video: IDLE.into(), ..Default::default() }), self.0.lock().unwrap());
        all.retain(|b| b.strong_count() > 0);
        all.push(Arc::downgrade(&b));
        b
    }

    /// Bitrate video dan byte file, dijumlahkan.
    fn total(&self) -> (u64, u64) {
        let (mut video, mut files) = (0, 0);
        for b in self.0.lock().unwrap().iter().filter_map(Weak::upgrade) { video += b.video.load(Relaxed) as u64; files += b.files.load(Relaxed) as u64; }
        (video.max(IDLE as u64), files)
    }
}

/// Sebelum ada sesi.
const IDLE: u32 = 2_000_000;

#[derive(Debug)]
pub struct MediaCcFactory(pub Arc<Pool>);

impl ControllerFactory for MediaCcFactory {
    fn build(self: Arc<Self>, _now: Instant, _mtu: u16) -> Box<dyn Controller> {
        Box::new(MediaCc { pool: self.0.clone(), rtt: Duration::from_millis(50) })
    }
}

#[derive(Debug, Clone)]
struct MediaCc { pool: Arc<Pool>, rtt: Duration }

impl Controller for MediaCc {
    fn on_ack(&mut self, _now: Instant, _sent: Instant, _bytes: u64, _pn: u64, _app_limited: bool, rtt: &RttEstimator) {
        self.rtt = rtt.get().min(Duration::from_millis(500));
    }

    fn on_congestion_event(&mut self, _: Instant, _: Instant, _: bool, _: bool, _: u64, _: u64) {}
    fn on_mtu_update(&mut self, _: u16) {}

    fn window(&self) -> u64 {
        // Harus cukup untuk semua yang terkirim sebelum host sadar viewer hilang.
        // Bila penuh, QUIC bungkam sampai beberapa detik setelah jaringan pulih.
        let (video, files) = self.pool.total();
        FLOOR + (2.0 * video as f64 / 8.0 * (self.rtt.as_secs_f64() + 1.0)) as u64 + files
    }

    fn clone_box(&self) -> Box<dyn Controller> { Box::new(self.clone()) }
    fn initial_window(&self) -> u64 { FLOOR }
    fn into_any(self: Box<Self>) -> Box<dyn Any> { self }
}
