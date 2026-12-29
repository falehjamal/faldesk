//! Memilih QP (kualitas) tiap frame. Pengatur bitrate bawaan encoder dibuat
//! untuk film: ia mulai buram lalu menambal. Untuk layar kerja, gerakan dari
//! gambar yang sudah tajam itu murah, jadi ketajaman dipertahankan dan hanya
//! pergantian isi besar yang sementara diturunkan.
use crate::rate::fps_for;

pub const BEST: u32 = 26;
pub const WORST: u32 = 50;
/// Kenaikan QP yang memangkas separuh ukuran frame besar berisi teks (hasil ukur).
const HALVING: f64 = 9.0;

pub struct Quality { qp: f64, step: f64, spiked: bool, frame_bytes: f64 }

impl Default for Quality { fn default() -> Self { Self { qp: 32.0, step: 4.0, spiked: false, frame_bytes: 0.0 } } }

/// Frame terbesar yang boleh dikirim: satu detik jatah jaringan.
pub fn cap(bps: u32) -> usize { bps as usize / 8 }

/// QP pengganti bila frame melebihi `cap`; `None` bila sudah cukup kecil.
pub fn retry(qp: u32, bytes: usize, bps: u32) -> Option<u32> {
    let over = bytes as f64 / cap(bps) as f64;
    (over > 1.2 && qp < WORST).then(|| (qp + (HALVING * over.log2()).ceil().max(2.0) as u32).min(WORST))
}

impl Quality {
    /// `moving`: isi layar berubah. Bila tidak, frame ini hanya mempertajam.
    pub fn next(&self, moving: bool) -> u32 {
        let qp = if moving { self.qp } else { self.qp - self.step };
        qp.round().clamp(BEST as f64, WORST as f64) as u32
    }

    /// Ketajaman dulu, baru kelancaran: bila gerakan sudah tajam dan jatah masih
    /// sisa, fps naik melebihi patokan bitrate-nya.
    pub fn fps(&self, bps: u32) -> u32 {
        let base = fps_for(bps);
        if self.qp > BEST as f64 + 3.0 || self.frame_bytes == 0.0 { return base; }
        let affordable = bps as f64 / 8.0 * 0.7 / self.frame_bytes.max(200.0);
        (affordable as u32).clamp(base, 60)
    }

    pub fn observe(&mut self, qp: u32, bytes: usize, bps: u32, fps: u32, moving: bool) {
        self.qp = qp as f64;
        if moving {
            let b = bytes as f64;
            self.frame_bytes = if self.frame_bytes == 0.0 { b } else { self.frame_bytes * 0.8 + b * 0.2 };
            let ratio = bytes.max(1) as f64 / (bps as f64 / 8.0 / fps.max(1) as f64);
            // Lonjakan sekali, misalnya ganti halaman, bukan tanda gerakan mahal.
            // Bila berturut-turut, ketajaman mengalah sedikit demi kelancaran.
            let spike = ratio >= 4.0;
            if !spike || self.spiked { self.qp += if ratio > 1.0 { (3.0 * ratio.log2()).min(5.0) } else { (1.5 * ratio.log2()).max(-2.0) }; }
            self.spiked = spike;
            self.step = 4.0;
        } else {
            self.spiked = false;
            // Langkah penajaman dijaga pendek supaya tidak menghalangi gerakan baru.
            let spent = bytes as f64 / (cap(bps) as f64 * 0.4);
            if spent > 1.0 { self.step = (self.step / 2.0).max(1.0); } else if spent < 0.33 { self.step = (self.step * 1.5).min(8.0); }
        }
        self.qp = self.qp.clamp(BEST as f64, WORST as f64);
    }

    /// Layar sudah tajam lewat cara lain; gerakan berikutnya mulai dari sini.
    pub fn settle(&mut self, qp: u32) { self.qp = qp as f64; }

    pub fn sharp(&self) -> bool { self.qp <= BEST as f64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_frame_is_shrunk_to_about_one_second() {
        // Halaman teks 256 KB pada QP 28, di 1 Mbps.
        let qp = retry(28, 256_000, 1_000_000).unwrap();
        let size = 256_000.0 * 2f64.powf(-((qp - 28) as f64) / HALVING);
        assert!((90_000.0..130_000.0).contains(&size), "QP {qp}: {size}");
        assert_eq!(retry(28, 100_000, 1_000_000), None);
        assert_eq!(retry(WORST, 900_000, 200_000), None);
    }

    #[test]
    fn cheap_motion_stays_sharp_and_costly_motion_backs_off() {
        let mut q = Quality::default();
        for _ in 0..20 { let qp = q.next(true); q.observe(qp, 1_000, 500_000, 10, true); }
        assert_eq!(q.next(true), BEST);
        for _ in 0..20 { let qp = q.next(true); q.observe(qp, 20_000, 500_000, 10, true); }
        assert!(q.next(true) >= 45);
    }

    #[test]
    fn spare_bandwidth_buys_smoothness_only_once_sharp() {
        let mut q = Quality::default();
        for _ in 0..30 { let qp = q.next(true); q.observe(qp, 2_000, 2_000_000, 30, true); }
        assert_eq!(q.fps(2_000_000), 60);
        for _ in 0..30 { let qp = q.next(true); q.observe(qp, 30_000, 2_000_000, 30, true); }
        assert_eq!(q.fps(2_000_000), 30);
    }

    #[test]
    fn idle_screen_always_ends_up_sharp() {
        let mut q = Quality { qp: 50.0, ..Default::default() };
        let steps = (0..100).take_while(|_| { let qp = q.next(false); q.observe(qp, 40_000, 500_000, 10, false); !q.sharp() }).count();
        assert!(steps < 30, "{steps} langkah");
    }
}
