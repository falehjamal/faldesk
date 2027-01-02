//! Encoder dan decoder di CPU, seperti yang dipakai di Linux dan Windows 7.
#![cfg(soft)]
use rf_media::{Texture, decoder::Decoder, gpu::Gpu, h264, init_thread, pipeline::Pipeline, synth::{SIZE, page, psnr, view}, view::View};
use std::time::Instant;

struct Viewer { dec: Decoder, view: View }

impl Viewer {
    fn new() -> Self { Self { dec: Decoder::new(&Gpu).unwrap(), view: View::default() } }
    fn see(&mut self, data: &[u8], size: (u32, u32)) -> &[u8] {
        let pics = self.dec.decode(data, 0).unwrap();
        assert_eq!(pics.len(), 1, "decoder menahan frame");
        self.view.draw(&pics[0], size);
        &self.view.px
    }
}

/// Halaman baru, gulir dua detik, lalu diam, di jaringan selaju `bps`.
fn run(bps: u32, sharp_within: u32, scroll_db: f64) {
    init_thread().unwrap();
    let (mut pipe, mut v) = (Pipeline::new(&Gpu, SIZE, bps).unwrap(), Viewer::new());
    let (tall, mut known) = (page(SIZE.1 * 3), h264::Parameters::default());
    let (mut took, mut worst, mut last, mut sharp_at, mut total) = (vec![], 99f64, 0.0, None, 0);
    for n in 0..120u32 {
        let (scroll, still) = (n.clamp(20, 60) * 12 - 240, !(20..=60).contains(&n));
        if still && n > 0 && pipe.sharp() { continue; }
        let px = view(&tall, scroll);
        let src = Texture::from_bgra(SIZE, px).unwrap();
        let t = Instant::now();
        let out = pipe.encode(&src, n as u64 * 33_333, n == 0, bps, 30, !still || n == 0).unwrap();
        took.push(t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(out.len(), 1, "encoder menahan frame {n}");
        // Bentuk yang dipakai penampil Mac dan Android harus utuh.
        let f = h264::split(&out[0].data);
        assert_eq!((f.sps.is_some(), f.pps.is_some()), (out[0].key, out[0].key), "frame {n}");
        known.update(&f);
        assert!(known.complete() && !f.body.is_empty());
        total += out[0].data.len();
        last = psnr(px, v.see(&out[0].data, SIZE));
        if !still { worst = worst.min(last); }
        if last >= 35.0 && sharp_at.is_none() { sharp_at = Some(n); }
    }
    took.sort_by(f64::total_cmp);
    println!("{:5} kbps | encode median {:.0} ms, maks {:.0} ms | gulir terburuk {worst:.1} dB, akhir {last:.1} dB | tajam di frame {sharp_at:?} | {} KB", bps / 1000, took[took.len() / 2], took[took.len() - 1], total / 1000);
    assert!(sharp_at.is_some_and(|n| n <= sharp_within) && worst >= scroll_db && last >= 35.0);
}

#[test]
fn text_stays_readable_on_a_slow_network() { run(1_500_000, 12, 33.0); }

#[test]
fn text_is_sharp_on_lan() { run(20_000_000, 3, 38.0); }

/// Halaman yang pertama kali terpaksa dikirim buram harus menajam selama layarnya diam,
/// dan guliran sesudahnya tetap murah. Tiap langkahnya dilihat, karena encoder bisa saja
/// mengaku menajamkan tanpa mengirim apa pun.
#[test]
fn a_blurry_page_gets_sharp_while_nothing_moves() {
    let (bps, tall) = (300_000, page(SIZE.1 * 3));
    let (mut pipe, mut v) = (Pipeline::new(&Gpu, SIZE, bps).unwrap(), Viewer::new());
    let src = Texture::from_bgra(SIZE, view(&tall, 0)).unwrap();
    let mut seen = vec![];
    for n in 0..60u64 {
        if n > 0 && pipe.sharp() { break; }
        let out = pipe.encode(&src, n * 200_000, n == 0, bps, 5, n == 0).unwrap();
        seen.push((out[0].data.len() / 1000, psnr(view(&tall, 0), v.see(&out[0].data, SIZE))));
    }
    println!("KB dan dB selama diam: {seen:.1?}");
    let (first, last) = (seen[0].1, seen[seen.len() - 1].1);
    assert!(pipe.sharp() && last >= 38.0 && last > first + 2.0, "{first:.1} menjadi {last:.1} dB");
    let mut cost = vec![];
    for n in 1..=5u32 {
        let src = Texture::from_bgra(SIZE, view(&tall, n * 12)).unwrap();
        let out = pipe.encode(&src, 20_000_000 + n as u64 * 33_333, false, 20_000_000, 30, true).unwrap();
        let db = psnr(view(&tall, n * 12), v.see(&out[0].data, SIZE));
        cost.push((out[0].data.len() / 1000, db));
    }
    println!("KB dan dB selama digulir lagi: {cost:.1?}");
    assert!(cost.iter().all(|c| c.0 <= 60 && c.1 >= 36.0), "{cost:?}");
}

#[test]
fn scrolling_is_cheap_at_any_distance() {
    let (tall, mut cost) = (page(SIZE.1 * 3), vec![]);
    for d in [1u32, 2, 3, 6, 10, 16, 30, 50, 100, 240] {
        let mut pipe = Pipeline::new(&Gpu, SIZE, 20_000_000).unwrap();
        for (i, scroll) in [0, 0, d, d * 2].into_iter().enumerate() {
            let out = pipe.encode(&Texture::from_bgra(SIZE, view(&tall, scroll)).unwrap(), i as u64 * 16_667, i == 0, 20_000_000, 60, true).unwrap();
            if i == 3 { cost.push((d, out[0].data.len() / 1000)); }
        }
    }
    println!("KB per jarak gulir: {cost:?}");
    for (d, kb) in cost { assert!(kb <= 60 + d as usize / 3, "gulir {d} piksel butuh {kb} KB"); }
}

/// Jendela yang lebih kecil dari videonya tetap berisi seluruh gambarnya.
#[test]
fn a_small_window_shows_the_whole_picture() {
    let px: Vec<u8> = (0..SIZE.0 * SIZE.1).flat_map(|i| if i % SIZE.0 < SIZE.0 / 2 { [255, 255, 255, 255] } else { [40, 40, 200, 255] }).collect();
    let out = Pipeline::new(&Gpu, SIZE, 20_000_000).unwrap().encode(&Texture::from_bgra(SIZE, &px).unwrap(), 0, true, 20_000_000, 60, true).unwrap();
    let mut v = Viewer::new();
    let shown = v.see(&out[0].data, (1000, 800));
    let at = |x: usize, y: usize| <[u8; 3]>::try_from(&shown[(y * 1000 + x) * 4..][..3]).unwrap();
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 12);
    assert!(near(at(250, 400), [255, 255, 255]) && near(at(750, 400), [40, 40, 200]), "{:?} {:?}", at(250, 400), at(750, 400));
    assert_eq!((at(500, 20), at(500, 780)), ([0; 3], [0; 3]), "tepi atas dan bawah harus hitam");
}

/// Hanya untuk mengukur, misalnya setelah mengubah `color.rs`.
#[test]
#[ignore = "mengukur"]
fn how_long_each_step_takes() {
    use rf_media::color::{Scaler, Yuv, to_bgra, to_yuv};
    let (px, mut yuv, mut back, mut small) = (page(SIZE.1), Yuv::default(), vec![], vec![0; 1366 * 768 * 4]);
    yuv.fit(SIZE);
    let scaler = Scaler::new(SIZE, (1366, 768));
    let time = |what: &str, f: &mut dyn FnMut()| { let mut all: Vec<_> = (0..60).map(|_| { let t = Instant::now(); f(); t.elapsed().as_secs_f64() * 1000.0 }).collect(); all.sort_by(f64::total_cmp); println!("{what}: {:.1} ms", all[30]); };
    time("BGRA ke YUV", &mut || to_yuv(&px, SIZE.0 as usize * 4, &mut yuv));
    time("YUV ke BGRA", &mut || to_bgra(&yuv, &mut back));
    time("dikecilkan ke 1366x768", &mut || scaler.run(&back, &mut small, 1366 * 4, (0, 0)));
    let out = Pipeline::new(&Gpu, SIZE, 20_000_000).unwrap().encode(&Texture::from_bgra(SIZE, &px).unwrap(), 0, true, 20_000_000, 60, true).unwrap();
    let mut dec = Decoder::new(&Gpu).unwrap();
    time("decode keyframe", &mut || { dec.decode(&out[0].data, 0).unwrap(); });
}

/// Untuk `roundtrip.rs`, dan sebaliknya. `RF_H264`: letak rekamannya. Tiap frame
/// didahului panjangnya, empat byte.
#[test]
#[ignore = "menulis rekaman"]
fn record_frames_for_the_gpu_decoder() {
    let (mut pipe, tall, mut all) = (Pipeline::new(&Gpu, SIZE, 8_000_000).unwrap(), page(SIZE.1 * 2), vec![]);
    for n in 0..90u32 {
        for e in pipe.encode(&Texture::from_bgra(SIZE, view(&tall, n * 6)).unwrap(), n as u64 * 16_667, n == 0, 8_000_000, 60, true).unwrap() { all.extend((e.data.len() as u32).to_le_bytes()); all.extend(e.data); }
    }
    std::fs::write(std::env::var_os("RF_H264").unwrap(), all).unwrap();
}

#[test]
#[ignore = "butuh rekaman"]
fn frames_from_the_gpu_encoder_are_understood() {
    let all = std::fs::read(std::env::var_os("RF_H264").unwrap()).unwrap();
    let (mut v, tall, mut at, mut n, mut worst, mut took) = (Viewer::new(), page(SIZE.1 * 2), 0, 0u32, 99f64, vec![]);
    while at < all.len() {
        let len = u32::from_le_bytes(all[at..at + 4].try_into().unwrap()) as usize;
        let t = Instant::now();
        let px = v.see(&all[at + 4..at + 4 + len], SIZE);
        took.push(t.elapsed().as_millis());
        worst = worst.min(psnr(view(&tall, n * 6), px));
        (at, n) = (at + 4 + len, n + 1);
    }
    took.sort();
    println!("{n} frame, terburuk {worst:.1} dB, decode median {} ms", took[took.len() / 2]);
    assert!(n > 0 && worst > 33.0);
}
