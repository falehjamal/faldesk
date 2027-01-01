//! Warna dan ukuran gambar di CPU: BGRA ke I420 untuk encoder, dan sebaliknya untuk
//! layar. Rumusnya BT.709 rentang terbatas, sama dengan yang dipakai GPU di Windows 10.
//!
//! Hitungannya sengaja muat di 16 bit, supaya kompiler mengerjakan banyak piksel sekaligus.

use std::cell::RefCell;

/// Gambar I420; baris Y selebar `size.0`, baris U dan V separuhnya.
#[derive(Default)]
pub struct Yuv { pub size: (u32, u32), pub y: Vec<u8>, pub u: Vec<u8>, pub v: Vec<u8> }

impl Yuv {
    pub fn fit(&mut self, size: (u32, u32)) {
        if self.size == size { return; }
        let (n, half) = ((size.0 * size.1) as usize, (size.0.div_ceil(2) * size.1.div_ceil(2)) as usize);
        self.size = size;
        self.y.resize(n, 16);
        for p in [&mut self.u, &mut self.v] { p.resize(half, 128); }
    }
}

/// Tiap potongan dikerjakan thread sendiri bila gambarnya besar.
fn lanes(rows: usize, width: usize) -> usize {
    if rows * width < 400_000 { return 1; }
    std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 4)
}

/// `stride`: byte per baris di `src`, yang boleh lebih lebar dari `out`. Ukuran `out` genap.
pub fn to_yuv(src: &[u8], stride: usize, out: &mut Yuv) {
    let (w, h) = (out.size.0 as usize, out.size.1 as usize);
    let pairs = (h / 2).div_ceil(lanes(h, w)).max(1);
    std::thread::scope(|s| {
        let parts = out.y.chunks_mut(pairs * 2 * w).zip(out.u.chunks_mut(pairs * w / 2)).zip(out.v.chunks_mut(pairs * w / 2));
        let mut jobs = parts.enumerate().map(|(n, ((y, u), v))| move || {
            for (i, ((y, u), v)) in y.chunks_exact_mut(w * 2).zip(u.chunks_exact_mut(w / 2)).zip(v.chunks_exact_mut(w / 2)).enumerate() {
                let at = (n * pairs + i) * 2 * stride;
                let (a, b) = (&src[at..at + w * 4], &src[at + stride..at + stride + w * 4]);
                let (ya, yb) = y.split_at_mut(w);
                luma(a, ya);
                luma(b, yb);
                chroma(a, b, u, v);
            }
        });
        let first = jobs.next();
        for j in jobs { s.spawn(j); }
        if let Some(mut f) = first { f(); }
    });
}

/// Membuat versi AVX2 dari satu fungsi, yang dipilih saat berjalan. Kodenya sama;
/// kompiler hanya boleh mengerjakan lebih banyak piksel sekaligus.
macro_rules! fast {
    ($(#[$m:meta])* fn $name:ident($($a:ident: $t:ty),*) $body:block) => {
        $(#[$m])*
        fn $name($($a: $t),*) {
            #[inline(always)]
            fn plain($($a: $t),*) $body
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2")]
                fn wide($($a: $t),*) { plain($($a),*) }
                // SAFETY: prosesornya baru saja dipastikan mengenal AVX2.
                if is_x86_feature_detected!("avx2") { return unsafe { wide($($a),*) }; }
            }
            plain($($a),*)
        }
    };
}

/// Satu piksel sebagai angka: biru di byte terbawah, lalu hijau dan merah.
#[inline(always)]
fn pixel(p: &[u8; 4]) -> u32 { u32::from_le_bytes(*p) }

fast! {
fn luma(px: &[u8], y: &mut [u8]) {
    for (p, y) in px.as_chunks::<4>().0.iter().zip(y) {
        let p = pixel(p);
        *y = (((p & 255) * 16 + (p >> 8 & 255) * 157 + (p >> 16 & 255) * 47 + 128 >> 8) + 16) as u8;
    }
}
}

fast! {
fn chroma(a: &[u8], b: &[u8], u: &mut [u8], v: &mut [u8]) {
    for (((a, b), u), v) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0).zip(u).zip(v) {
        let four = [&a[..4], &a[4..], &b[..4], &b[4..]].map(|p| pixel(p.try_into().unwrap()));
        // Biru dan merah dijumlahkan sekaligus: masing-masing punya ruang 16 bit.
        let (br, g) = four.iter().fold((0, 0), |(br, g), p| (br + (p & 0xff00ff), g + (p >> 8 & 255)));
        let (b, g, r) = (((br & 0xffff) + 2 >> 2) as i32, (g + 2 >> 2) as i32, ((br >> 16) + 2 >> 2) as i32);
        *u = ((112 * b - 86 * g - 26 * r + 128 >> 8) + 128) as u8;
        *v = ((112 * r - 102 * g - 10 * b + 128 >> 8) + 128) as u8;
    }
}
}

const fn k(v: f64) -> i32 { (v * 8192.0 + 0.5) as i32 }
const KY: i32 = k(1.164383);
const RV: i32 = k(1.792741);
const GU: i32 = k(0.213249);
const GV: i32 = k(0.532909);
const BU: i32 = k(2.112402);

/// Perkalian yang hasilnya tinggal empat bit pecahan.
#[inline(always)]
fn mul(v: i16, k: i32) -> i16 { ((v as i32 * k) >> 16) as i16 }

/// Andil warna satu baris untuk tiap pikselnya: merah, hijau, lalu biru.
#[derive(Default)]
struct Tint([Vec<i16>; 3]);

fast! {
fn tint(u: &[u8], v: &[u8], to: &mut Tint) {
    let [r, g, b] = &mut to.0;
    for (((u, v), r), (g, b)) in u.iter().zip(v).zip(r.as_chunks_mut::<2>().0).zip(g.as_chunks_mut::<2>().0.iter_mut().zip(b.as_chunks_mut::<2>().0)) {
        let (u, v) = ((*u as i16 - 128) << 7, (*v as i16 - 128) << 7);
        (*r, *g, *b) = ([mul(v, RV); 2], [mul(u, GU) + mul(v, GV); 2], [mul(u, BU); 2]);
    }
}
}

fast! {
/// Satu baris menjadi BGRA.
fn row(y: &[u8], tint: &Tint, out: &mut [u8]) {
    let [r, g, b] = &tint.0;
    for ((((y, r), g), b), out) in y.iter().zip(r).zip(g).zip(b).zip(out.as_chunks_mut::<4>().0) {
        let y = mul((*y as i16 - 16) << 7, KY) + 8;
        let c = |v: i16| (v >> 4).clamp(0, 255) as u32;
        *out = (c(y + b) | c(y - g) << 8 | c(y + r) << 16 | 0xff00_0000).to_le_bytes();
    }
}
}

/// Seluruh gambar menjadi BGRA rapat.
pub fn to_bgra(src: &Yuv, out: &mut Vec<u8>) {
    let (w, h) = (src.size.0 as usize, src.size.1 as usize);
    out.resize(w * h * 4, 255);
    let band = h.div_ceil(lanes(h, w)).next_multiple_of(2);
    each_band(out, band, w * 4, |n, line| {
        thread_local! { static TINT: RefCell<Tint> = RefCell::default(); }
        TINT.with_borrow_mut(|t| {
            let c = n / 2 * (w / 2);
            for p in &mut t.0 { p.resize(w, 0); }
            tint(&src.u[c..][..w / 2], &src.v[c..][..w / 2], t);
            row(&src.y[n * w..][..w], t, line);
        });
    });
}

fn each_band(out: &mut [u8], band: usize, stride: usize, f: impl Fn(usize, &mut [u8]) + Sync) {
    std::thread::scope(|s| {
        let f = &f;
        let mut jobs = out.chunks_mut(band * stride).enumerate().map(|(b, part)| move || for (i, line) in part.chunks_exact_mut(stride).enumerate() { f(b * band + i, line); });
        let first = jobs.next();
        for j in jobs { s.spawn(j); }
        if let Some(mut j) = first { j(); }
    });
}

/// Piksel sumber yang membentuk satu piksel hasil, dan bobotnya dari 128.
struct Taps { from: Vec<u32>, weight: Vec<i16>, count: usize }

impl Taps {
    /// Segitiga selebar jarak antar hasil: halus saat diperbesar, dan tidak melewatkan
    /// garis tipis saat diperkecil.
    fn new(src: u32, dst: u32) -> Self {
        let step = src as f64 / dst as f64;
        let wide = step.max(1.0);
        let count = ((wide * 2.0).ceil() as usize + 1).min(src as usize);
        let (mut from, mut weight) = (vec![], vec![]);
        for d in 0..dst {
            let center = (d as f64 + 0.5) * step - 0.5;
            let first = ((center - wide).floor() as i64 + 1).clamp(0, src as i64 - count as i64);
            let raw: Vec<f64> = (0..count as i64).map(|i| (1.0 - ((first + i) as f64 - center).abs() / wide).max(0.0)).collect();
            let sum: f64 = raw.iter().sum::<f64>().max(1e-9);
            let mut w: Vec<i16> = raw.iter().map(|r| (r / sum * 128.0).round() as i16).collect();
            // Jumlahnya harus persis, supaya putih tetap putih.
            let most = (0..count).max_by_key(|i| w[*i]).unwrap_or(0);
            w[most] += 128 - w.iter().sum::<i16>();
            from.push(first as u32);
            weight.extend(w);
        }
        Self { from, weight, count }
    }

    fn at(&self, d: usize) -> (usize, &[i16]) { (self.from[d] as usize, &self.weight[d * self.count..][..self.count]) }
}

fast! {
/// Mengubah lebar satu baris.
fn across(x: &Taps, from: &[u8], to: &mut [u8]) {
    for (d, to) in to.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (first, weight) = x.at(d);
        let mut c = [64i16; 4];
        for (p, k) in from[first * 4..][..weight.len() * 4].as_chunks::<4>().0.iter().zip(weight) { for i in 0..4 { c[i] += p[i] as i16 * k; } }
        *to = c.map(|c| (c >> 7) as u8);
    }
}
}

/// Mengubah ukuran gambar BGRA. Bobotnya dihitung sekali untuk tiap pasangan ukuran.
pub struct Scaler { pub from: (u32, u32), pub to: (u32, u32), x: Taps, y: Taps }

impl Scaler {
    pub fn new(from: (u32, u32), to: (u32, u32)) -> Self { Self { from, to, x: Taps::new(from.0, to.0), y: Taps::new(from.1, to.1) } }

    /// Menulis ke persegi seukuran `to` yang mulai di `at` piksel dalam `out`.
    pub fn run(&self, src: &[u8], out: &mut [u8], stride: usize, at: (usize, usize)) {
        let (w, h, line) = (self.to.0 as usize, self.to.1 as usize, self.from.0 as usize * 4);
        let out = &mut out[at.1 * stride..(at.1 + h) * stride];
        each_band(out, h.div_ceil(lanes(h, w)), stride, |n, to| {
            thread_local! { static SUM: RefCell<Vec<u8>> = const { RefCell::new(vec![]) }; }
            SUM.with_borrow_mut(|sum| {
                sum.resize(line, 0);
                let (first, weight) = self.y.at(n);
                blend(src, first, weight, line, sum);
                across(&self.x, sum, &mut to[at.0 * 4..][..w * 4]);
            });
        });
    }
}

fast! {
/// Beberapa baris sumber menjadi satu.
fn blend(src: &[u8], first: usize, weight: &[i16], line: usize, out: &mut [u8]) {
    const PART: usize = 256;
    let mut acc = [0i16; PART];
    for (n, out) in out.chunks_mut(PART).enumerate() {
        let acc = &mut acc[..out.len()];
        acc.fill(64);
        for (i, k) in weight.iter().enumerate() {
            if *k == 0 { continue; }
            for (a, p) in acc.iter_mut().zip(&src[(first + i) * line + n * PART..][..out.len()]) { *a += *p as i16 * k; }
        }
        for (o, a) in out.iter_mut().zip(acc) { *o = (*a >> 7) as u8; }
    }
}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(size: (u32, u32), c: [u8; 4]) -> Vec<u8> { c.repeat((size.0 * size.1) as usize) }

    #[test]
    fn colors_survive_the_trip() {
        let size = (64, 32);
        for c in [[0, 0, 0, 255], [255, 255, 255, 255], [128, 128, 128, 255], [255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [40, 90, 200, 255]] {
            let (mut y, mut back) = (Yuv::default(), vec![]);
            y.fit(size);
            to_yuv(&flat(size, c), 64 * 4, &mut y);
            to_bgra(&y, &mut back);
            for p in back.chunks_exact(4) { for i in 0..4 { assert!(p[i].abs_diff(c[i]) <= 3, "{c:?} menjadi {p:?}"); } }
        }
    }

    #[test]
    fn threads_and_wide_rows_do_not_change_the_picture() {
        let (w, h, pad) = (1000usize, 802usize, 24usize);
        let px: Vec<u8> = (0..(w + pad) * h * 4).map(|i| (i * 7 % 251) as u8).collect();
        let (mut all, mut one) = (Yuv::default(), Yuv::default());
        all.fit((w as u32, h as u32));
        to_yuv(&px, (w + pad) * 4, &mut all);
        one.fit((w as u32, 2));
        for pair in [0, 200, 400] {
            to_yuv(&px[pair * 2 * (w + pad) * 4..], (w + pad) * 4, &mut one);
            assert!(all.y[pair * 2 * w..][..w * 2] == one.y[..] && all.u[pair * w / 2..][..w / 2] == one.u[..] && all.v[pair * w / 2..][..w / 2] == one.v[..], "baris {pair}");
        }
    }

    #[test]
    fn scaling_keeps_white_white_and_stays_in_its_place() {
        for (from, to) in [((1920, 1080), (1366, 768)), ((1920, 1080), (300, 170)), ((800, 600), (1600, 1200)), ((2, 2), (9, 5)), ((1920, 1080), (1919, 3))] {
            let (stride, rows) = ((to.0 as usize + 10) * 4, to.1 as usize + 6);
            let mut out = vec![7u8; stride * rows];
            Scaler::new(from, to).run(&flat(from, [255, 255, 255, 255]), &mut out, stride, (4, 3));
            for y in 0..rows { for x in 0..stride / 4 {
                let inside = (4..4 + to.0 as usize).contains(&x) && (3..3 + to.1 as usize).contains(&y);
                assert_eq!(out[y * stride + x * 4], if inside { 255 } else { 7 }, "{from:?} ke {to:?} di {x},{y}");
            } }
        }
    }

    /// Garis satu piksel tidak boleh hilang saat gambarnya dikecilkan.
    #[test]
    fn thin_lines_do_not_vanish() {
        let (from, to) = ((1920u32, 4u32), (640u32, 4u32));
        for x in 900..903 {
            let mut px = flat(from, [255, 255, 255, 255]);
            for y in 0..4 { px[((y * 1920 + x) * 4) as usize..][..3].fill(0); }
            let mut out = vec![0; 640 * 4 * 4];
            Scaler::new(from, to).run(&px, &mut out, 640 * 4, (0, 0));
            assert!(out[..640 * 4].chunks(4).map(|p| p[0]).min().unwrap() < 200, "garis di {x}");
        }
    }
}
