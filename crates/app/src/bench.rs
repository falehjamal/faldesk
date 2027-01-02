//! Host dan viewer lengkap di satu proses, lewat jaringan buruk buatan.
use crate::control::{Control, Source, now_us};
use crate::files::{self, News};
use crate::host;
use crate::paint::{Paint, decode_loop};
use crate::viewer::{self, Pass, SHOW_QUEUE, Shared, Show, Status, Target};
use rf_media::bar::{Lane, Wish};
use rf_media::decoder::Picture;
use anyhow::{Context, Result, ensure};
use rf_media::synth::{SIZE, Synth, page, psnr, view};
use rf_media::gpu::Gpu;
use rf_net::emulate::{HOST_BIND, Link, Spec, VIEWER_BIND};
use rf_net::{EndpointAddr, Node, Options, SecretKey};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tokio::time::sleep;

pub struct Plan { pub spec: Spec, pub secs: u64, pub cut_secs: u64, /** Transfer sebesar ini selama layar bergulir. */ pub file_mb: u64, /** Dari viewer ke host. */ pub back: bool, /** Dua arah sekaligus. */ pub both: bool, /** File didahulukan daripada layar. */ pub rush: bool, /** Tamu lain yang ikut menonton lewat jaringan serupa. */ pub guests: usize }

struct Seen { shots: Vec<(u64, u64)>, sharpness: f64 }

pub async fn run(plan: Plan) -> Result<()> {
    // Dua pertiga waktu menggulung teks (kasus terberat), sisanya diam.
    let active = Duration::from_secs(plan.secs * 2 / 3);
    let node = async |host: bool| {
        let bind = Some(if host { HOST_BIND } else { VIEWER_BIND }.parse()?);
        Node::start(Options { secret: SecretKey::generate(), host_name: host.then(|| "bench".into()), mdns: false, bind, server: None, web: None }).await
    };
    let (h, v) = (node(true).await?, node(false).await?);
    let link = Link::start(*h.endpoint.bound_sockets().first().context("host tanpa port")?, plan.spec)?;
    let addr = EndpointAddr::new(h.endpoint.id()).with_ip_addr(link.addr);
    let pin = rf_net::pair::random_pin()?;
    let control = Control::new(pin.clone(), plan.file_mb > 0, Default::default(), || {});
    let dir = std::env::temp_dir().join(format!("faldesk-bench-{}", std::process::id()));
    let file = dir.join("contoh.bin");
    if plan.file_mb > 0 {
        std::fs::create_dir_all(dir.join("tiba"))?;
        std::fs::File::create(&file)?.set_len(plan.file_mb * 1_000_000)?;
        let _ = (control.files.dir.set(dir.join("tiba")), control.files.preset.set(vec![file.clone()]));
    }
    let (host_end, host_at, pin2) = (h.endpoint.clone(), h.endpoint.bound_sockets()[0], pin.clone());
    let server = tokio::spawn(async move { host::serve(&h, Source::Synthetic(active), control).await });

    let (show, frames) = mpsc::sync_channel::<Show>(SHOW_QUEUE);
    let shared = Shared::default();
    shared.rush.store(plan.rush, Relaxed);
    let s = shared.clone();
    let painter = std::thread::spawn(move || paint(frames, &s, active));
    let (input, mut input_rx) = tokio::sync::mpsc::unbounded_channel();
    let connects = Arc::new(AtomicU32::new(0));
    let (s, c, began) = (shared.clone(), connects.clone(), now_us());
    let client = tokio::spawn(async move {
        let r = viewer::run(&v, &Target { addr, pass: Pass::Pin { pin, save: false }, me: "bench".into() }, show, s, &mut input_rx, move |st| match st {
            Status::Connected { .. } => { c.fetch_add(1, Relaxed); }
            Status::Lost(e) => println!("  terputus: {e}"),
            _ => {}
        }).await;
        v.endpoint.close().await;
        r
    });

    // Hanya menghitung gambar yang tiba, tanpa membukanya, supaya yang terukur beban di host.
    let (mut others, mut links) = (vec![], vec![]);
    for _ in 0..plan.guests {
        let (n, l) = (node(false).await?, Link::start(host_at, plan.spec)?);
        let to = Target { addr: EndpointAddr::new(host_end.id()).with_ip_addr(l.addr), pass: Pass::Pin { pin: pin2.clone(), save: false }, me: "penonton".into() };
        links.push(l);
        let (show, frames) = mpsc::sync_channel::<Show>(100_000);
        let (keep, mut rx) = tokio::sync::mpsc::unbounded_channel();
        others.push((frames, keep));
        tokio::spawn(async move { let _ = viewer::run(&n, &to, show, Shared::default(), &mut rx, |_| {}).await; });
    }

    let (wish, wishes) = tokio::sync::mpsc::unbounded_channel();
    let moved = Arc::new(std::sync::Mutex::new(vec![]));
    let (m, asked) = (moved.clone(), Instant::now());
    let mover = tokio::spawn(files::run(shared.link.subscribe(), wishes, Default::default(), dir.join("tiba"), move |l, n| match n {
        News::Done { .. } => m.lock().unwrap().push((l, asked.elapsed())),
        News::Failed(e) => println!("  transfer gagal: {e}"),
        _ => {}
    }));
    if plan.file_mb > 0 {
        if plan.back || plan.both { wish.send(Wish::Send(vec![file]))?; }
        if !plan.back || plan.both { wish.send(Wish::Fetch { folder: false })?; }
    }

    let t = Instant::now();
    let mut peak = 0;
    let mut prev = 0;
    let mut up_at = None;
    while t.elapsed() < Duration::from_secs(plan.secs) {
        sleep(Duration::from_secs(1)).await;
        let total = link.bytes_down.load(Relaxed);
        peak = peak.max(total - prev);
        prev = total;
        let cut_at = plan.secs / 3;
        let now = t.elapsed().as_secs();
        let down = plan.cut_secs > 0 && (cut_at..cut_at + plan.cut_secs).contains(&now);
        if link.down.swap(down, Relaxed) && !down { up_at = Some(now_us()); }
    }
    for (n, (frames, _)) in others.iter().enumerate() { println!("  tamu {}: {} gambar", n + 2, frames.try_iter().filter(|s| matches!(s, Show::Frame(_))).count()); }
    drop((others, links));
    mover.abort();
    drop(input);
    client.await??;
    host_end.close().await;
    server.abort();
    if plan.file_mb > 0 { let _ = std::fs::remove_dir_all(&dir); }
    let seen = painter.join().map_err(|_| anyhow::anyhow!("thread decode panik"))??;
    ensure!(!seen.shots.is_empty(), "tidak ada gambar yang sampai");

    // Hanya selama layar benar-benar bergulir, sejak gambar pertama terlihat.
    let end = now_us().saturating_sub(Synth::started().context("layar contoh tidak pernah dibuka")?.elapsed().as_micros() as u64) + active.as_micros() as u64;
    let mut ms: Vec<f64> = seen.shots.iter().filter(|(ts, _)| *ts < end).map(|(ts, at)| (at - ts) as f64 / 1000.0).collect();
    let fps = ms.len() as f64 / (end.saturating_sub(seen.shots[0].0) as f64 / 1e6).max(0.001);
    ms.sort_by(f64::total_cmp);
    let pick = |p: f64| ms[((ms.len() - 1) as f64 * p) as usize];
    let freeze = seen.shots.windows(2).filter(|w| w[1].0 < end).map(|w| w[1].1 - w[0].1).max().unwrap_or(0);
    let back = up_at.map(|up| seen.shots.iter().find(|(_, at)| *at > up).map_or("tidak pernah".into(), |(_, at)| format!("{} ms", (at - up) / 1000)));
    println!(
        "loss {}% delay {} ms batas {} kbps putus {} dtk | gambar pertama {} ms | gulir {fps:.1} fps | delay layar p50 {:.0} p95 {:.0} ms | beku terlama {} ms | pakai rata {} puncak {} kbps | minta keyframe {} | sambungan {} | pulih {} | tajam saat diam {:.1} dB",
        plan.spec.loss_pct, plan.spec.delay_ms, plan.spec.kbps, plan.cut_secs, (seen.shots[0].1 - began) / 1000, pick(0.5), pick(0.95), freeze / 1000,
        prev * 8 / 1000 / plan.secs, peak * 8 / 1000, shared.key_requests.load(Relaxed), connects.load(Relaxed), back.unwrap_or_else(|| "-".into()), seen.sharpness,
    );
    if plan.file_mb > 0 {
        let took = moved.lock().unwrap();
        for (l, t) in took.iter() { println!("  {} {} MB: {:.1} dtk, rata-rata {:.1} MB/dtk", if *l == Lane::Send { "kirim" } else { "ambil" }, plan.file_mb, t.as_secs_f64(), plan.file_mb as f64 / t.as_secs_f64()); }
        if took.len() < 1 + plan.both as usize { println!("  file {} MB: ada yang belum selesai", plan.file_mb); }
    }
    Ok(())
}

/// Pengganti jendela: gambar terakhir, yang isinya bisa dibaca lagi.
#[cfg(not(soft))]
struct Canvas { conv: rf_media::convert::Converter, shown: rf_media::Texture }
#[cfg(not(soft))]
impl Canvas {
    fn new(gpu: &Gpu) -> Result<Self> {
        use rf_media::{BGRA, RENDER_TARGET, convert::{Converter, Direction}};
        Ok(Self { shown: gpu.texture(SIZE.0, SIZE.1, BGRA, RENDER_TARGET)?, conv: Converter::new(gpu, SIZE, SIZE, Direction::YuvToRgb)? })
    }
    fn draw(&mut self, pic: &Picture) -> Result<()> { let all = rf_media::convert::rect(SIZE.0, SIZE.1); self.conv.run(&pic.texture, pic.slice, all, &self.shown, all) }
    fn read(&self, gpu: &Gpu) -> Result<Vec<u8>> { gpu.read_bgra(&self.shown, SIZE.0, SIZE.1) }
}
#[cfg(soft)]
struct Canvas(rf_media::view::View);
#[cfg(soft)]
impl Canvas {
    fn new(_: &Gpu) -> Result<Self> { Ok(Self(Default::default())) }
    fn draw(&mut self, pic: &Picture) -> Result<()> { self.0.draw(pic, SIZE); Ok(()) }
    fn read(&self, _: &Gpu) -> Result<Vec<u8>> { Ok(self.0.px.clone()) }
}

fn paint(rx: mpsc::Receiver<Show>, shared: &Shared, active: Duration) -> Result<Seen> {
    rf_media::init_thread()?;
    let gpu = Gpu::new(None)?;
    let mut canvas = Canvas::new(&gpu)?;
    let mut shots = vec![];
    decode_loop(&gpu, rx, shared, |_, _, p| {
        if let Paint::New { pic, ts_us } = p {
            canvas.draw(pic)?;
            shots.push((ts_us, now_us()));
        }
        Ok(())
    })?;
    // Layar akhirnya diketahui, jadi hasil di viewer bisa dibandingkan persis.
    let tall = page(SIZE.1 * 3);
    let sharpness = psnr(view(&tall, Synth::scroll_at(active)), &canvas.read(&gpu)?);
    Ok(Seen { shots, sharpness })
}
