use std::time::{Duration, Instant};

pub const MIN_BPS: u32 = 200_000;
pub const MAX_BPS: u32 = 20_000_000;

/// Saat bandwidth turun yang dikorbankan adalah fps, bukan resolusi.
pub fn fps_for(bps: u32) -> u32 {
    match bps {
        5_000_000.. => 60,
        1_000_000.. => 30,
        500_000.. => 15,
        300_000.. => 10,
        _ => 5,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub loss: f32,
    pub rtt: Duration,
    /// Bitrate yang benar-benar terkirim sejak sampel sebelumnya.
    pub sent_bps: u32,
    /// Yang benar-benar tiba di viewer: saat macet, inilah kapasitas jaringannya.
    pub received_bps: u32,
}

/// Pengatur bitrate berbasis delay: antrean yang memanjang di router terlihat
/// sebagai RTT naik jauh sebelum paket mulai hilang.
#[derive(Debug)]
pub struct RateController {
    bps: f64,
    min_rtt: Option<Duration>,
    last_cut: Option<Instant>,
}

impl RateController {
    pub fn new(start_bps: u32) -> Self {
        Self { bps: start_bps.clamp(MIN_BPS, MAX_BPS) as f64, min_rtt: None, last_cut: None }
    }

    pub fn bps(&self) -> u32 { self.bps as u32 }

    /// Pindah jalur, misalnya LAN ke relay. RTT dasar yang lama tidak berlaku:
    /// tanpa ini, RTT relay yang wajar dibaca sebagai macet terus-menerus.
    pub fn path_changed(&mut self) { (self.min_rtt, self.last_cut) = (None, None); }

    pub fn update(&mut self, s: Sample, now: Instant) -> u32 {
        // RTT dasar boleh naik pelan, supaya pindah jaringan tidak dianggap macet selamanya.
        let base = self.min_rtt.map_or(s.rtt, |m| m.mul_f64(1.002).min(s.rtt));
        self.min_rtt = Some(base);
        // Layar diam tidak membuktikan apa pun soal kapasitas, baik naik maupun turun.
        if (s.sent_bps as f64) < self.bps * 0.5 { return self.bps(); }

        let queue = s.rtt.saturating_sub(base);
        let short = queue < Duration::from_millis(15);
        // Paket hilang tanpa antrean itu gangguan WiFi, bukan jaringan penuh:
        // mengurangi laju tidak akan menolong, kecuali sudah sangat parah.
        let congested = queue > Duration::from_millis(40) || (s.loss > 0.10 && !short) || s.loss > 0.30;
        if congested {
            if self.last_cut.is_none_or(|t| now - t >= s.rtt.max(Duration::from_millis(300))) {
                self.bps = self.bps.min(s.received_bps as f64) * 0.85;
                self.last_cut = Some(now);
            }
        } else if short {
            // Sampai batasnya pertama kali ditemukan, naik lebih cepat.
            self.bps *= if self.last_cut.is_none() { 1.15 } else { 1.05 };
        }
        self.bps = self.bps.clamp(MIN_BPS as f64, MAX_BPS as f64);
        self.bps()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn grows_only_when_capacity_is_exercised() {
        let (t, mut r) = (Instant::now(), RateController::new(1_000_000));
        r.update(Sample { loss: 0.0, rtt: MS(5), sent_bps: 10_000, received_bps: 10_000 }, t);
        assert_eq!(r.bps(), 1_000_000);
        r.update(Sample { loss: 0.0, rtt: MS(5), sent_bps: 900_000, received_bps: 900_000 }, t);
        assert!(r.bps() > 1_000_000);
    }

    #[test]
    fn backs_off_on_queueing_before_any_loss() {
        let (t, mut r) = (Instant::now(), RateController::new(4_000_000));
        r.update(Sample { loss: 0.0, rtt: MS(5), sent_bps: 4_000_000, received_bps: 4_000_000 }, t);
        let before = r.bps();
        r.update(Sample { loss: 0.0, rtt: MS(90), sent_bps: 4_000_000, received_bps: 4_000_000 }, t + MS(200));
        assert!(r.bps() < before);
    }

    #[test]
    fn moving_from_lan_to_relay_is_not_congestion() {
        let (t, mut r) = (Instant::now(), RateController::new(8_000_000));
        let s = |rtt| Sample { loss: 0.0, rtt: MS(rtt), sent_bps: 8_000_000, received_bps: 8_000_000 };
        r.update(s(1), t);
        r.path_changed();
        for i in 1..10 { r.update(s(70), t + MS(200 * i)); }
        assert!(r.bps() >= 8_000_000);
    }

    #[test]
    fn random_wifi_loss_does_not_hold_the_rate_down() {
        let (t, mut r) = (Instant::now(), RateController::new(1_000_000));
        for i in 0..50u64 { let b = r.bps(); r.update(Sample { loss: 0.05, rtt: MS(8), sent_bps: b, received_bps: b }, t + MS(200 * i)); }
        assert!(r.bps() > 5_000_000);
    }

    /// Salah tebak di awal harus dikoreksi dalam satu laporan, bukan bertahap.
    #[test]
    fn first_congestion_jumps_straight_to_measured_capacity() {
        let (t, mut r) = (Instant::now(), RateController::new(2_000_000));
        r.update(Sample { loss: 0.0, rtt: MS(80), sent_bps: 2_000_000, received_bps: 500_000 }, t);
        r.update(Sample { loss: 0.0, rtt: MS(300), sent_bps: 2_000_000, received_bps: 500_000 }, t + MS(200));
        assert!((400_000..500_000).contains(&r.bps()), "{}", r.bps());
    }

    /// Link 1 Mbps dengan antrean: harus menetap dekat kapasitas dari atas maupun bawah.
    #[test]
    fn converges_near_link_capacity() {
        for start in [8_000_000, 200_000] {
            let (t0, mut r) = (Instant::now(), RateController::new(start));
            let (cap, mut queue_bits, mut sum, mut n) = (1_000_000f64, 0f64, 0f64, 0u32);
            for i in 0..600u64 {
                let sent = r.bps() as f64;
                queue_bits = (queue_bits + (sent - cap) * 0.2).clamp(0.0, cap * 0.5);
                let loss = if queue_bits >= cap * 0.5 { ((sent - cap) / sent).max(0.0) } else { 0.0 };
                let rtt = MS(20) + Duration::from_secs_f64(queue_bits / cap);
                r.update(Sample { loss: loss as f32, rtt, sent_bps: sent as u32, received_bps: sent.min(cap) as u32 }, t0 + MS(200 * i));
                if i >= 300 { sum += r.bps() as f64; n += 1; }
            }
            let avg = sum / n as f64;
            assert!((600_000.0..1_300_000.0).contains(&avg), "start {start}: rata-rata {avg}");
        }
    }

    #[test]
    fn low_bandwidth_costs_fps() {
        assert_eq!([fps_for(8_000_000), fps_for(1_500_000), fps_for(400_000), fps_for(200_000)], [60, 30, 10, 5]);
    }
}
