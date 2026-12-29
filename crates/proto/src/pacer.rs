//! Antrean kirim host. Paket dilepas merata sesuai bitrate, supaya satu
//! keyframe tidak membanjiri router; kiriman ulang selalu didahulukan.
use crate::video::Header;
use bytes::Bytes;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub struct Pacer {
    urgent: VecDeque<Bytes>,
    normal: VecDeque<Bytes>,
    bytes: usize,
    key_queued: bool,
    budget: f64,
    last: Instant,
}

impl Pacer {
    pub fn new(now: Instant) -> Self {
        Self { urgent: VecDeque::new(), normal: VecDeque::new(), bytes: 0, key_queued: false, budget: 0.0, last: now }
    }

    pub fn queued_bytes(&self) -> usize { self.bytes }
    pub fn is_empty(&self) -> bool { self.bytes == 0 }

    /// Keyframe masih antre: permintaan keyframe baru tidak perlu dilayani.
    pub fn key_queued(&self) -> bool { self.key_queued }

    pub fn push_frame(&mut self, packets: &[Bytes], key: bool) {
        // Setelah keyframe, frame lama yang belum terkirim tidak berguna lagi.
        if key { self.clear(); }
        self.key_queued |= key;
        self.bytes += packets.iter().map(Bytes::len).sum::<usize>();
        self.normal.extend(packets.iter().cloned());
    }

    /// Membuang semua antrean, misalnya saat viewer tidak terdengar lagi.
    pub fn clear(&mut self) {
        self.normal.clear();
        self.urgent.clear();
        (self.bytes, self.key_queued) = (0, false);
    }

    pub fn push_resend(&mut self, packets: Vec<Bytes>) {
        for p in packets {
            let id = |b: &Bytes| Header::parse(b).map(|h| (h.frame, h.idx));
            if self.urgent.iter().any(|q| id(q) == id(&p)) { continue; }
            self.bytes += p.len();
            self.urgent.push_back(p);
        }
    }

    /// Paket yang boleh dikirim sekarang.
    pub fn take(&mut self, now: Instant, bps: u32) -> Vec<Bytes> {
        // Sedikit di atas target, supaya antrean selalu bisa habis.
        let per_sec = bps as f64 / 8.0 * 1.25;
        let burst = (per_sec * 0.010).max(2400.0);
        self.budget = (self.budget + per_sec * (now - self.last).as_secs_f64()).min(burst);
        self.last = now;
        let mut out = vec![];
        while self.budget > 0.0 {
            let Some(p) = self.urgent.pop_front().or_else(|| self.normal.pop_front()) else { break };
            self.budget -= p.len() as f64;
            self.bytes -= p.len();
            out.push(p);
        }
        if self.normal.is_empty() { self.key_queued = false; }
        out
    }

    /// Perkiraan waktu untuk menghabiskan antrean.
    pub fn drain_time(&self, bps: u32) -> Duration { Duration::from_secs_f64(self.bytes as f64 * 8.0 / (bps.max(1) as f64 * 1.25)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::Packetizer;

    #[test]
    fn spreads_a_keyframe_and_lets_resends_jump_the_queue() {
        let t = Instant::now();
        let (mut tx, mut p) = (Packetizer::new(4), Pacer::new(t));
        let old = tx.packetize(&[1; 5_000], false, 0, 1200).unwrap().to_vec();
        p.push_frame(&old, false);
        let key = tx.packetize(&[2; 100_000], true, 0, 1200).unwrap().to_vec();
        p.push_frame(&key, true);
        assert!(p.key_queued());
        let mut sent = vec![];
        for ms in 1..=100u64 { sent.extend(p.take(t + Duration::from_millis(ms), 1_000_000)); }
        let bytes: usize = sent.iter().map(Bytes::len).sum();
        assert!((13_000..20_000).contains(&bytes), "{bytes} byte dalam 100 ms");
        assert!(sent.iter().all(|b| Header::parse(b).unwrap().frame == 1), "frame lama harus dibuang");

        p.push_resend(vec![key[0].clone(), key[0].clone()]);
        let next = p.take(t + Duration::from_millis(120), 1_000_000);
        assert_eq!(next[0], key[0]);
        assert_ne!(next.get(1), Some(&key[0]), "kiriman ulang kembar harus disatukan");
        p.take(t + Duration::from_secs(1), 1_000_000_000);
        for ms in 0..200 { p.take(t + Duration::from_millis(1000 + ms), 1_000_000_000); }
        assert!(p.is_empty() && !p.key_queued());
    }
}
