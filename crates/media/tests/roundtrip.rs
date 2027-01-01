//! Encode lalu decode di GPU asli, pada link bandwidth rendah dalam waktu semu.
#![cfg(all(windows, not(soft)))]
use rf_media::{BGRA, RENDER_TARGET, Texture, convert::*, decoder::Decoder, gpu::Gpu, init_thread, pipeline::Pipeline, synth::{SIZE, page, psnr, view}};
use rf_proto::rate::fps_for;
use std::time::Instant;

struct Viewer { dec: Decoder, conv: Converter, shown: Texture }

#[derive(Default)]
struct Phase { frames: u32, first_ms: u64, sharp_ms: Option<u64>, worst: f64, last: f64, max_kb: usize }

/// Halaman baru, gulir dua detik, lalu lompat ke halaman lain. Meniru host:
/// frame berikutnya baru dibuat setelah yang lama hampir habis terkirim.
fn run(bps: u32) -> ([Phase; 3], Vec<f64>) {
    init_thread().unwrap();
    let gpu = Gpu::new(None).unwrap();
    let mut pipe = Pipeline::new(&gpu, SIZE, bps).unwrap();
    let mut v = Viewer {
        dec: Decoder::new(&gpu).unwrap(),
        conv: Converter::new(&gpu, SIZE, SIZE, Direction::YuvToRgb).unwrap(),
        shown: gpu.texture(SIZE.0, SIZE.1, BGRA, RENDER_TARGET).unwrap(),
    };
    let mut known = rf_media::h264::Parameters::default();
    let tall = page(SIZE.1 * 4);
    let (fps, mut now, mut cost, mut key, mut prev) = (fps_for(bps), 0u64, vec![], true, None);
    let starts = [0u64, 8000, 10_000, 18_000];
    let phases = [0, 1, 2].map(|n| {
        let mut p = Phase { worst: 99.0, ..Default::default() };
        now = now.max(starts[n]);
        while now < starts[n + 1] {
            let scroll = match n { 0 => 0, 1 => ((now - starts[1]) as u32 * 360 / 1000 / 2) * 2, _ => SIZE.1 * 2 + 300 };
            let moving = prev != Some(scroll);
            if !moving && pipe.sharp() { now += 1000 / fps as u64; continue; }
            prev = Some(scroll);
            let px = view(&tall, scroll);
            let src = gpu.upload_bgra(SIZE.0, SIZE.1, px).unwrap();
            let t = Instant::now();
            let out = pipe.encode(&src, now * 1000, std::mem::take(&mut key), bps, fps, moving).unwrap();
            assert_eq!(out.len(), 1, "encoder menahan frame");
            // Bentuk yang dipakai viewer Mac harus utuh untuk keluaran encoder asli.
            let f = rf_media::h264::split(&out[0].data);
            assert_eq!(f.sps.is_some(), out[0].key, "SPS harus ada di keyframe, dan hanya di sana");
            assert!(!known.update(&f) || out[0].key, "parameter berubah di tengah: periksa viewer Mac dengan GPU ini");
            assert!(known.complete());
            let (mut at, mut kinds) = (0, vec![]);
            while at < f.body.len() { let n = u32::from_be_bytes(f.body[at..at + 4].try_into().unwrap()) as usize; kinds.push(f.body[at + 4] & 0x1f); at += 4 + n; }
            assert!(at == f.body.len() && kinds.contains(&if out[0].key { 5 } else { 1 }), "{kinds:?}");
            let bytes = out[0].data.len();
            let pics = v.dec.decode(&out[0].data, now * 1000).unwrap();
            assert_eq!(pics.len(), 1, "decoder menahan frame");
            v.conv.run(&pics[0].texture, pics[0].slice, rect(SIZE.0, SIZE.1), &v.shown, rect(SIZE.0, SIZE.1)).unwrap();
            cost.push(t.elapsed().as_secs_f64() * 1000.0);
            let arrive = now + bytes as u64 * 8000 / bps as u64;
            p.last = psnr(px, &gpu.read_bgra(&v.shown, SIZE.0, SIZE.1).unwrap());
            if std::env::var_os("RF_TRACE").is_some() { println!("{} kbps t={now} gulir={scroll} {}{} KB {:.1} dB", bps / 1000, if out[0].key { "KEY " } else { "" }, bytes / 1000, p.last); }
            p.worst = p.worst.min(p.last);
            p.max_kb = p.max_kb.max(bytes / 1000);
            if p.frames == 0 { p.first_ms = arrive - starts[n]; }
            if p.last >= 35.0 && p.sharp_ms.is_none() { p.sharp_ms = Some(arrive - starts[n]); }
            p.frames += 1;
            now = (now + 1000 / fps as u64).max(arrive.saturating_sub(50));
        }
        p
    });
    cost.sort_by(f64::total_cmp);
    (phases, cost)
}

fn check(bps: u32, sharp_within_ms: u64, scroll_db: f64) {
    let ([open, scroll, jump], cost) = run(bps);
    for (name, p) in [("halaman baru", &open), ("gulir", &scroll), ("lompat halaman", &jump)] {
        println!("{:4} kbps {name:14} {:3} frame | pertama {:4} ms | tajam {:?} ms | terburuk {:.1} akhir {:.1} dB | frame terbesar {} KB",
            bps / 1000, p.frames, p.first_ms, p.sharp_ms, p.worst, p.last, p.max_kb);
    }
    println!("{:4} kbps encode+decode median {:.0} ms, maks {:.0} ms", bps / 1000, cost[cost.len() / 2], cost[cost.len() - 1]);
    for p in [&open, &jump] {
        assert!(p.first_ms <= 1500, "gambar pertama {} ms", p.first_ms);
        assert!(p.sharp_ms.is_some_and(|t| t <= sharp_within_ms), "tajam setelah {:?} ms", p.sharp_ms);
    }
    assert!(scroll.worst >= scroll_db, "gulir turun ke {:.1} dB", scroll.worst);
}

#[test]
fn text_at_500_kbps() { check(500_000, 6500, 30.0); }

#[test]
fn text_at_1500_kbps() { check(1_500_000, 3000, 33.0); }

#[test]
fn text_on_lan() { check(20_000_000, 300, 38.0); }

/// Untuk `cpu.rs`, dan sebaliknya: encoder GPU di sini harus terbaca decoder CPU di Linux
/// dan Windows 7. `RF_H264`: letak rekamannya. Tiap frame didahului panjangnya, empat byte.
#[test]
#[ignore = "menulis rekaman"]
fn record_frames_for_the_cpu_decoder() {
    init_thread().unwrap();
    let gpu = Gpu::new(None).unwrap();
    let mut pipe = Pipeline::new(&gpu, SIZE, 8_000_000).unwrap();
    let (tall, mut all) = (page(SIZE.1 * 2), vec![]);
    for n in 0..90u32 {
        let src = gpu.upload_bgra(SIZE.0, SIZE.1, view(&tall, n * 6)).unwrap();
        for e in pipe.encode(&src, n as u64 * 16_667, n == 0, 8_000_000, 60, true).unwrap() { all.extend((e.data.len() as u32).to_le_bytes()); all.extend(e.data); }
    }
    std::fs::write(std::env::var_os("RF_H264").unwrap(), all).unwrap();
}

#[test]
#[ignore = "butuh rekaman"]
fn frames_from_the_cpu_encoder_are_understood() {
    init_thread().unwrap();
    let all = std::fs::read(std::env::var_os("RF_H264").unwrap()).unwrap();
    let gpu = Gpu::new(None).unwrap();
    let (mut dec, conv) = (Decoder::new(&gpu).unwrap(), Converter::new(&gpu, SIZE, SIZE, Direction::YuvToRgb).unwrap());
    let shown = gpu.texture(SIZE.0, SIZE.1, BGRA, RENDER_TARGET).unwrap();
    let (tall, mut at, mut n, mut worst) = (page(SIZE.1 * 2), 0, 0u32, 99f64);
    while at < all.len() {
        let len = u32::from_le_bytes(all[at..at + 4].try_into().unwrap()) as usize;
        let pics = dec.decode(&all[at + 4..at + 4 + len], n as u64 * 16_667).unwrap();
        assert_eq!(pics.len(), 1, "decoder menahan frame {n}");
        conv.run(&pics[0].texture, pics[0].slice, rect(SIZE.0, SIZE.1), &shown, rect(SIZE.0, SIZE.1)).unwrap();
        worst = worst.min(psnr(view(&tall, n * 6), &gpu.read_bgra(&shown, SIZE.0, SIZE.1).unwrap()));
        (at, n) = (at + 4 + len, n + 1);
    }
    println!("{n} frame, terburuk {worst:.1} dB");
    assert!(n > 0 && worst > 33.0);
}

/// Setelan encoder yang salah membuat jarak gulir tertentu 20 kali lebih mahal.
#[test]
fn scrolling_is_cheap_at_any_distance() {
    init_thread().unwrap();
    let gpu = Gpu::new(None).unwrap();
    let conv = Converter::new(&gpu, SIZE, SIZE, Direction::RgbToYuv).unwrap();
    let nv12 = gpu.texture(SIZE.0, SIZE.1, rf_media::NV12, RENDER_TARGET).unwrap();
    let tall = page(SIZE.1 * 4);
    let mut enc = rf_media::encoder::Encoder::new(&gpu, SIZE, 5_000_000).unwrap();
    let (mut cost, mut ts) = (vec![], 0);
    for d in [1u32, 2, 3, 4, 5, 6, 8, 10, 12, 16, 20, 30, 36, 50, 64, 100, 120, 240] {
        for (i, scroll) in [0, 0, d, d * 2].into_iter().enumerate() {
            let src = gpu.upload_bgra(SIZE.0, SIZE.1, view(&tall, scroll)).unwrap();
            conv.run(&src, 0, rect(SIZE.0, SIZE.1), &nv12, rect(SIZE.0, SIZE.1)).unwrap();
            enc.set_qp(28);
            ts += 16_667;
            let out = enc.encode(&nv12, ts, i == 0).unwrap();
            if i == 3 { cost.push((d, out[0].data.len() / 1000)); }
        }
    }
    println!("KB per jarak gulir: {cost:?}");
    // Baris yang baru terlihat memang butuh data, sekitar 0,2 KB per baris.
    for (d, kb) in cost { assert!(kb <= 12 + d as usize / 5, "gulir {d} piksel butuh {kb} KB"); }
}

/// Monitor yang diputar: hasilnya harus sama dengan memutar pikselnya sendiri,
/// dan ukuran tegaknya harus bisa dikirim.
#[test]
fn turned_monitors_come_out_upright() {
    use windows::Win32::Graphics::Direct3D11::{D3D11_VIDEO_PROCESSOR_ROTATION_90 as R90, D3D11_VIDEO_PROCESSOR_ROTATION_180 as R180, D3D11_VIDEO_PROCESSOR_ROTATION_270 as R270};
    init_thread().unwrap();
    let gpu = Gpu::new(None).unwrap();
    let (w, h) = SIZE;
    let tall = page(h);
    let px = view(&tall, 0);
    let src = gpu.upload_bgra(w, h, px).unwrap();
    for (by, size) in [(R90, (h, w)), (R180, (w, h)), (R270, (h, w))] {
        let last = gpu.texture(size.0, size.1, BGRA, RENDER_TARGET).unwrap();
        Converter::new(&gpu, SIZE, size, Direction::Turn(by)).unwrap().run(&src, 0, rect(w, h), &last, rect(size.0, size.1)).unwrap();
        let mut want = vec![0; px.len()];
        for y in 0..h {
            for x in 0..w {
                let (tx, ty) = match by { R90 => (h - 1 - y, x), R180 => (w - 1 - x, h - 1 - y), _ => (y, w - 1 - x) };
                let (to, from) = ((ty * size.0 + tx) as usize * 4, (y * w + x) as usize * 4);
                want[to..to + 4].copy_from_slice(&px[from..from + 4]);
            }
        }
        let db = psnr(&want, &gpu.read_bgra(&last, size.0, size.1).unwrap());
        println!("putar {}: {db:.1} dB", by.0);
        assert!(db > 45.0, "putar {}: {db:.1} dB", by.0);
        let out = Pipeline::new(&gpu, size, 20_000_000).unwrap().encode(&last, 0, true, 20_000_000, 60, true).unwrap();
        assert!(out[0].key);
    }
}

/// Dua GPU `Gpu` terpisah, seperti di dua proses.
#[test]
fn pictures_cross_between_processes_unharmed() {
    use rf_media::capture::Grab;
    use rf_media::share::{Reader, Writer};
    use std::time::Duration;
    init_thread().unwrap();
    let (here, there) = (Gpu::new(None).unwrap(), Gpu::new(None).unwrap());
    let w = Writer::new(&here, SIZE).unwrap();
    let r = Reader::open(&there, w.hand(unsafe { windows::Win32::System::Threading::GetCurrentProcess() }).unwrap(), SIZE).unwrap();
    assert_eq!(r.grab(&there, Duration::ZERO).unwrap(), Grab::Same, "belum ada gambar");
    let tall = page(SIZE.1 * 2);
    for scroll in [0, 400, 1000] {
        let px = view(&tall, scroll);
        w.put(&here, &here.upload_bgra(SIZE.0, SIZE.1, px).unwrap()).unwrap();
        let t = Instant::now();
        assert_eq!(r.grab(&there, Duration::from_millis(500)).unwrap(), Grab::New);
        println!("sampai dalam {:?}", t.elapsed());
        assert!(there.read_bgra(r.texture(), SIZE.0, SIZE.1).unwrap() == px, "gambarnya berubah di jalan");
    }
    assert_eq!(r.grab(&there, Duration::ZERO).unwrap(), Grab::Same);
}
