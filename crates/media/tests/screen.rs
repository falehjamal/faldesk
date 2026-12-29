//! Layar asli. Hanya angka rata-rata yang dilihat, gambarnya tidak disimpan.
#![cfg(windows)]
use rf_media::capture::{Capture, Grab};
use std::time::{Duration, Instant};

#[test]
#[ignore = "membaca layar sungguhan"]
fn first_grab_has_a_picture() {
    let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).without_time().with_ansi(false).try_init();
    rf_media::init_process();
    rf_media::init_thread().unwrap();
    for round in 0..3 {
        let (gpu, mut cap) = Capture::open(0).unwrap();
        let t = Instant::now();
        let mut first = None;
        for _ in 0..12 {
            let g = cap.grab(&gpu, Duration::from_millis(30)).unwrap();
            if g == Grab::Same { continue; }
            let (w, h) = cap.size();
            let px = gpu.read_bgra(cap.texture(), w, h).unwrap();
            let lit = px.chunks(4).step_by(97).filter(|p| p[..3].iter().any(|c| *c > 8)).count() * 100 / (px.len() / 4 / 97);
            println!("putaran {round}: {g:?} setelah {:?}, {lit}% titik tidak hitam", t.elapsed());
            first.get_or_insert(lit);
        }
        assert!(first.is_some_and(|l| l > 1), "tangkapan pertama kosong: {first:?}");
    }
}
