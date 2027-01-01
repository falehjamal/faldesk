//! Memori harus kembali setelah sesi berakhir. Berkas sendiri, supaya
//! prosesnya tidak dipakai bersama tes lain yang juga memakai memori.
#![cfg(all(windows, not(soft)))]
use rf_media::{decoder::Decoder, gpu::Gpu, init_thread, pipeline::Pipeline, synth::{SIZE, page, view}};

#[repr(C)]
#[derive(Default)]
struct Counters { size: u32, faults: u32, sizes: [usize; 9] }

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, size: u32) -> i32;
}

/// Memori yang hanya dipakai proses ini, dalam MB.
fn private_mb() -> f64 {
    let mut c = Counters::default();
    c.size = size_of::<Counters>() as u32;
    assert_ne!(unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.size) }, 0);
    c.sizes[8] as f64 / 1048576.0
}

/// Satu sesi host dan viewer: thread, GPU, encoder, dan decoder baru.
fn session(bps: u32) {
    std::thread::spawn(move || {
        init_thread().unwrap();
        let gpu = Gpu::new(None).unwrap();
        let (mut pipe, mut dec) = (Pipeline::new(&gpu, SIZE, bps).unwrap(), Decoder::new(&gpu).unwrap());
        let tall = page(SIZE.1 * 2);
        for i in 0..12u32 {
            let src = gpu.upload_bgra(SIZE.0, SIZE.1, view(&tall, i * 6)).unwrap();
            for e in pipe.encode(&src, i as u64 * 16_000, i == 0, bps, 60, true).unwrap() { dec.decode(&e.data, i as u64 * 16_000).unwrap(); }
        }
    }).join().unwrap();
}

#[test]
fn memory_returns_after_every_session() {
    let used: Vec<f64> = (0..6).map(|i| { session(if i % 2 == 0 { 20_000_000 } else { 1_500_000 }); private_mb() }).collect();
    println!("MB setelah tiap sesi: {used:.0?}");
    // Sesi pertama memuat driver, jadi yang dinilai pertambahan sesudahnya.
    assert!(used[5] - used[1] < 40.0, "memori bertambah tiap sesi: {used:.0?} MB");
}
