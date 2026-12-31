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

/// Monitor hitam sekitar satu detik, sedangkan yang tertangkap tetap seperti semula.
#[test]
#[ignore = "menghitamkan layar sungguhan sebentar"]
fn a_black_screen_is_never_captured() {
    use rf_media::cover::{Cover, possible};
    use windows::Win32::Foundation::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;
    rf_media::init_process();
    rf_media::init_thread().unwrap();
    assert!(possible());
    let shot = || {
        let (gpu, mut cap) = Capture::open(0).unwrap();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(200) { cap.grab(&gpu, Duration::from_millis(20)).unwrap(); }
        gpu.read_bgra(cap.texture(), cap.size().0, cap.size().1).unwrap()
    };
    let covers = || unsafe { FindWindowW(w!("faldesk-cover"), None) }.ok();
    // Penutupnya ditemukan di atas `low`.
    let over = |h: HWND, low: HWND| unsafe {
        let mut w = low;
        while let Ok(next) = GetWindow(w, GW_HWNDPREV) { if next == h { return true; } w = next; }
        false
    };
    let before = shot();
    let cover = Cover::new("PC Penguji", || {}).unwrap();
    let h = covers().expect("penutupnya tidak ada");
    let during = shot();
    let (mut r, mut kind) = (RECT::default(), 0u32);
    unsafe { GetWindowRect(h, &mut r).unwrap(); GetWindowDisplayAffinity(h, &mut kind).unwrap(); }
    let whole = unsafe { [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|m| GetSystemMetrics(m)) };
    // Seperti menu: selalu di atas, dan muncul setelah penutupnya.
    let menu = unsafe { CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("Static"), w!("uji menu"), WS_POPUP | WS_VISIBLE, 0, 0, 60, 20, None, None, None, None).unwrap() };
    let t = Instant::now();
    while !over(h, menu) && t.elapsed() < Duration::from_secs(1) { std::thread::sleep(Duration::from_millis(1)); }
    let (raised, took) = (over(h, menu), t.elapsed());
    unsafe { DestroyWindow(menu).unwrap(); }
    drop(cover);
    let t = Instant::now();
    while covers().is_some() { assert!(t.elapsed() < Duration::from_secs(2), "penutupnya tertinggal"); std::thread::sleep(Duration::from_millis(5)); }

    let off = before.iter().zip(&during).filter(|(a, b)| a.abs_diff(**b) > 8).count() as f64 / before.len() as f64;
    println!("berubah {:.2}%, menu tertutup lagi dalam {took:?}", off * 100.0);
    assert_eq!((r.left, r.top, r.right - r.left, r.bottom - r.top), (whole[0], whole[1], whole[2], whole[3]));
    assert_eq!(kind, WDA_EXCLUDEFROMCAPTURE.0);
    assert!(raised, "menu tetap terlihat di atas layar hitam");
    assert!(off < 0.2, "layar hitamnya ikut tertangkap: {:.0}% berubah", off * 100.0);
}
