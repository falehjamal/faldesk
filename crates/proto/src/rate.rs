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

    /// Menurunkan lajunya sampai `max`. Yang dibatasi laju di dalamnya, bukan hasilnya saja, supaya
    /// jaringan yang menyempit sesudahnya tetap terlihat.
    pub fn cap(&mut self, max: u32) -> u32 { self.bps = self.bps.min(max as f64); self.bps() }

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

/// Laju transfer file, dalam byte per detik. Mengalah lebih dulu daripada
/// `RateController`: ia mundur di antrean 15 ms, saat video masih naik, jadi file
/// hanya memakai sisa jaringan. Dengan `rush` justru video yang mengalah: file baru
/// mundur setelah antreannya membuat video berhenti naik.
#[derive(Debug)]
pub struct Spare {
    rate: f64,
    min_rtt: Option<Duration>,
    /// Kapasitas yang terakhir terbukti. Di bawahnya boleh naik cepat.
    knee: f64,
    last_cut: Option<Instant>,
    pub rush: bool,
}

/// Batas bitrate video selama file didahulukan: layar tetap bisa dipakai, tidak lebih.
pub const RUSH_VIDEO: u32 = 1_500_000;
/// Yang tetap disisihkan untuk video saat itu; kurang dari ini bila laju sebelumnya sudah rendah.
pub const RUSH_LEAST: u32 = 500_000;
const SPARE_MIN: f64 = 8_000.0;
const SPARE_MAX: f64 = 120_000_000.0;

impl Spare {
    pub fn new(rtt: Duration) -> Self {
        Self { rate: if rtt < Duration::from_millis(10) { 1_000_000.0 } else { 100_000.0 }, min_rtt: None, knee: f64::INFINITY, last_cut: None, rush: false }
    }

    pub fn rate(&self) -> f64 { self.rate }

    /// Byte yang boleh berada di jalan. Dibatasi supaya jaringan yang putus tidak
    /// meninggalkan tumpukan yang harus dikirim ulang.
    pub fn room(&self, rtt: Duration) -> f64 { (self.rate * (rtt.as_secs_f64() + 0.15)).clamp(32_000.0, if self.rush { 16_000_000.0 } else { 4_000_000.0 }) }

    pub fn path_changed(&mut self) { (self.min_rtt, self.knee, self.last_cut) = (None, f64::INFINITY, None); }

    /// `got`: laju yang benar-benar tersimpan di penerima. Panggil tiap ~100 ms.
    pub fn update(&mut self, rtt: Duration, got: f64, now: Instant) {
        let base = self.min_rtt.map_or(rtt, |m| m.mul_f64(1.001).min(rtt));
        self.min_rtt = Some(base);
        let queue = rtt.saturating_sub(base);
        let (full, free) = if self.rush { (40, 25) } else { (15, 8) };
        if queue > Duration::from_millis(full) {
            if self.last_cut.is_none_or(|t| now - t >= rtt.max(Duration::from_millis(200))) {
                // Jaringan yang sempat putus tidak membuktikan kapasitasnya kecil.
                self.knee = got.max(if self.knee.is_finite() { self.knee * 0.7 } else { self.rate * 0.5 });
                // Yang didahulukan tidak jatuh jauh karena satu laporan yang macet: video sedang memberi jalan.
                self.rate = if self.rush { (self.rate.min(got) * 0.9).max(self.rate * 0.7) } else { self.rate.min(got) * 0.8 };
                self.last_cut = Some(now);
            }
        } else if queue < Duration::from_millis(free) && got > self.rate * 0.6 {
            // Naik hanya bila laju sekarang terpakai; bisa jadi disknya yang lambat.
            // Yang didahulukan tidak percaya kapasitas lama, karena terukur selagi berebut dengan video.
            let fast = if self.rush { queue < Duration::from_millis(8) } else { self.rate < self.knee * 0.7 };
            self.rate *= if fast { 1.25 } else { 1.05 };
        }
        self.rate = self.rate.clamp(SPARE_MIN, SPARE_MAX);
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

    /// Video dan file di satu link, dengan antrean. `need`: bitrate yang dibutuhkan
    /// video. Menghasilkan bagian video dan file, serta antrean terlama setelah mantap.
    fn share(cap: f64, need: f64, rush: bool) -> (f64, f64, Duration) {
        let (t0, base) = (Instant::now(), MS(20));
        let (mut video, mut file) = (RateController::new(1_000_000), Spare::new(base));
        file.rush = rush;
        let need = if rush { need.min(RUSH_VIDEO as f64) } else { need };
        let (mut queue, mut worst, mut sums) = (0f64, Duration::ZERO, (0f64, 0f64));
        for i in 0..900u64 {
            let (v, f) = ((video.bps() as f64).min(need), file.rate() * 8.0);
            let part = (cap / (v + f)).min(1.0);
            queue = (queue + (v + f - cap) * 0.1).clamp(0.0, cap * 0.25);
            let (rtt, now) = (base + Duration::from_secs_f64(queue / cap), t0 + MS(100 * i));
            file.update(rtt, f * part / 8.0, now);
            if i % 2 == 0 { video.update(Sample { loss: 0.0, rtt, sent_bps: v as u32, received_bps: (v * part) as u32 }, now); }
            if i >= 300 { sums = (sums.0 + v, sums.1 + f * part); worst = worst.max(rtt - base); }
        }
        (sums.0 / 600.0 / cap, sums.1 / 600.0 / cap, worst)
    }

    #[test]
    fn files_only_take_what_video_leaves() {
        for cap in [2e6, 10e6, 50e6] {
            let (_, file, worst) = share(cap, 0.0, false);
            assert!(file > 0.7, "layar diam di {cap}: file hanya memakai {file:.2}");
            assert!(worst < MS(40), "antrean {worst:?}");
            let (video, file, _) = share(cap, cap * 0.4, false);
            assert!(video > 0.37 && file > 0.3, "di {cap}: video {video:.2}, file {file:.2}");
        }
        let (video, file, _) = share(4e6, 20e6, false);
        assert!(video > 3.0 * file, "video butuh semuanya: video {video:.2}, file {file:.2}");
    }

    #[test]
    fn a_capped_rate_still_backs_off() {
        let (t, mut r) = (Instant::now(), RateController::new(8_000_000));
        let s = |rtt, got| Sample { loss: 0.0, rtt: MS(rtt), sent_bps: 1_500_000, received_bps: got };
        for i in 0..10 { r.update(s(20, 1_500_000), t + MS(200 * i)); assert_eq!(r.cap(RUSH_VIDEO), RUSH_VIDEO); }
        r.update(s(200, 500_000), t + MS(2000));
        assert!(r.cap(RUSH_VIDEO) < 500_000);
    }

    /// Didahulukan: file mendapat hampir semuanya walau video butuh banyak, tanpa antrean yang membuat mouse terasa berat.
    #[test]
    fn rushed_files_come_before_video() {
        for cap in [2e6, 10e6, 50e6] {
            let (video, file, worst) = share(cap, 20e6, true);
            let (_, calm, _) = share(cap, 20e6, false);
            assert!(file > 0.65 && file > calm, "di {cap}: video {video:.2}, file {file:.2}, biasanya {calm:.2}");
            assert!(worst < MS(100), "antrean {worst:?}");
        }
    }

    /// Berebut dengan video di awal tidak boleh membuatnya merangkak berdetik-detik sesudahnya.
    #[test]
    fn a_rushed_file_survives_one_stalled_report() {
        let (t, mut s) = (Instant::now(), Spare::new(MS(2)));
        s.rush = true;
        s.update(MS(2), 900_000.0, t);
        s.update(MS(120), 14_000.0, t + MS(200));
        for i in 3..8 { let r = s.rate(); s.update(MS(4), r, t + MS(100 * i)); }
        assert!(s.rate() > 1_000_000.0, "{:.0}", s.rate());
    }

    #[test]
    fn files_recover_quickly_after_a_blackout() {
        let (t, mut s) = (Instant::now(), Spare::new(MS(2)));
        for i in 0..40 { let r = s.rate(); s.update(MS(2), r.min(5e6), t + MS(100 * i)); }
        let before = s.rate();
        for i in 40..60 { s.update(MS(3000), 0.0, t + MS(100 * i)); }
        assert!(s.rate() < 10_000.0);
        let mut n = 60;
        while s.rate() < before * 0.2 { let r = s.rate(); s.update(MS(2), r, t + MS(100 * n)); n += 1; }
        assert!(n < 100, "perlu {} detik", (n - 60) / 10);
    }

    #[test]
    fn low_bandwidth_costs_fps() {
        assert_eq!([fps_for(8_000_000), fps_for(1_500_000), fps_for(400_000), fps_for(200_000)], [60, 30, 10, 5]);
    }
}
