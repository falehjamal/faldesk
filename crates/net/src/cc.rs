//! Pengatur kemacetan QUIC untuk video. Cubic bawaan memangkas laju setiap ada
//! paket hilang, padahal di WiFi itu biasa. Laju sesungguhnya diatur
//! `RateController` berdasarkan delay; di sini hanya batas atas dan pacing.
use iroh::endpoint::{Controller, ControllerFactory, RttEstimator};
use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const FLOOR: u64 = 256 * 1024;

#[derive(Debug)]
pub struct MediaCcFactory(pub Arc<AtomicU32>);

impl ControllerFactory for MediaCcFactory {
    fn build(self: Arc<Self>, _now: Instant, _mtu: u16) -> Box<dyn Controller> {
        Box::new(MediaCc { target: self.0.clone(), rtt: Duration::from_millis(50) })
    }
}

#[derive(Debug, Clone)]
struct MediaCc { target: Arc<AtomicU32>, rtt: Duration }

impl Controller for MediaCc {
    fn on_ack(&mut self, _now: Instant, _sent: Instant, _bytes: u64, _pn: u64, _app_limited: bool, rtt: &RttEstimator) {
        self.rtt = rtt.get().min(Duration::from_millis(500));
    }

    fn on_congestion_event(&mut self, _: Instant, _: Instant, _: bool, _: bool, _: u64, _: u64) {}
    fn on_mtu_update(&mut self, _: u16) {}

    fn window(&self) -> u64 {
        // Harus cukup untuk semua yang terkirim sebelum host sadar viewer hilang.
        // Bila penuh, QUIC bungkam sampai beberapa detik setelah jaringan pulih.
        let bytes_per_sec = self.target.load(Ordering::Relaxed) as f64 / 8.0;
        FLOOR + (2.0 * bytes_per_sec * (self.rtt.as_secs_f64() + 1.0)) as u64
    }

    fn clone_box(&self) -> Box<dyn Controller> { Box::new(self.clone()) }
    fn initial_window(&self) -> u64 { FLOOR }
    fn into_any(self: Box<Self>) -> Box<dyn Any> { self }
}
