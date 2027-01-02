//! Sisi yang dikendalikan: menerima viewer, mengirim layar, menjalankan input.
use crate::control::{Control, Guest, Source, dropped, now_us};
#[cfg(windows)]
use crate::agent::{self, Far};
use crate::clip;
use crate::files::{self, Line};
use crate::words::{FORGOTTEN, NO_PASSWORD, NOT_IN_YET, WOKEN, WRONG_PIN};
use anyhow::{Context, Result, bail, ensure};
use rf_media::awake::Awake;
use rf_media::capture::{Capture, Grab};
use rf_media::gpu::Gpu;
use rf_media::input::Injector;
use rf_media::pipeline::Pipeline;
use rf_media::synth::Synth;
#[cfg(windows)]
use rf_media::desktop;
use rf_media::{RECT, Texture, permit};
use rf_net::{AbortOnDrop, Budget, Connection, Node, pair, path, read_msg, wake, write_msg};
use rf_proto::files::hidden;
use rf_proto::msg::{Input, System, ToHost, ToViewer};
use rf_proto::pacer::Pacer;
use rf_proto::rate::{RUSH_LEAST, RUSH_VIDEO, RateController, Sample};
use rf_proto::video::Packetizer;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

/// Antrean lebih panjang dari ini berarti frame berikutnya dilewati saja.
const MAX_QUEUE: Duration = Duration::from_millis(50);
/// Viewer melapor tiap 200 ms. Bila diam selama ini, jaringannya putus:
/// berhenti mengirim, lalu lanjut dengan keyframe begitu ia terdengar lagi.
const SILENCE_US: u64 = 700_000;
/// Kiriman yang belum selesai ditunggu selama ini setelah jaringan tamunya putus.
const COME_BACK: Duration = Duration::from_secs(3600);
/// Selama file didahulukan, video tetap mendapat sebanyak ini, paling banyak sepersekian laju
/// sebelumnya. Encoder Mac memilih kualitasnya sendiri dan melewatkan gambar yang tidak muat,
/// jadi dengan jatah sekecil di Windows layarnya berhenti.
const RUSH_FLOOR: (u32, u32) = if cfg!(target_os = "macos") { (RUSH_VIDEO, 2) } else { (RUSH_LEAST, 8) };

/// Penjaga tebakan PIN, dan penjaga supaya orang di PC ini tidak dihujani permintaan.
#[derive(Default)]
struct Guards { pin: Mutex<pair::Guard>, ask: Mutex<pair::Guard> }

pub async fn serve(node: &Node, source: Source, control: Arc<Control>) -> Result<()> {
    let (guard, stages) = (Arc::new(Guards::default()), Arc::new(Stages::default()));
    let knocks = node.answer_knocks();
    tokio::pin!(knocks);
    loop {
        let incoming = tokio::select! { i = node.endpoint.accept() => i, _ = &mut knocks => None };
        let Some(incoming) = incoming else { break };
        let (source, control, guard, stages, budget) = (source.clone(), control.clone(), guard.clone(), stages.clone(), node.budget.open());
        let me = *node.endpoint.id().as_bytes();
        tokio::spawn(async move {
            let conn = match incoming.await { Ok(c) => c, Err(e) => return tracing::debug!("koneksi gagal: {e}") };
            let who = conn.remote_id().fmt_short().to_string();
            let r = session(conn.clone(), me, (source, stages), &control, &guard, budget).await;
            let was_guest = control.leave(&conn);
            match r {
                Ok(()) => tracing::info!("viewer {who} selesai"),
                Err(e) => tracing::info!("viewer {who} terputus: {e:#}"),
            }
            if !was_guest { return; }
            // Yang jaringannya putus mungkin kembali untuk melanjutkan kirimannya.
            if dropped(&conn) { tokio::time::sleep(COME_BACK).await; }
            if !control.is_here(conn.remote_id()) { control.files.clear(conn.remote_id()); }
        });
    }
    Ok(())
}

struct Out { packets: Packetizer, pacer: Pacer }

struct Live {
    conn: Connection,
    to_viewer: mpsc::UnboundedSender<ToViewer>,
    out: Mutex<Out>,
    wake: Condvar,
    want_key: AtomicBool,
    budget: Arc<Budget>,
    sent: AtomicU64,
    stop: AtomicBool,
    screen: Mutex<RECT>,
    heard_us: AtomicU64,
    /// Layar kunci, layar login, atau UAC sedang tampil; hanya bisa diklik lewat pembantu.
    #[cfg(windows)]
    away: AtomicBool,
}

impl Live {
    fn silent(&self) -> bool { now_us().saturating_sub(self.heard_us.load(Relaxed)) > SILENCE_US }
    fn stopped(&self) -> bool { self.stop.load(Relaxed) }
    fn bps(&self) -> u32 { self.budget.video.load(Relaxed) }
}

/// Menghentikan thread video dan pengirim, apa pun sebab sesi berakhir.
struct StopOnDrop(Arc<Live>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
        self.0.wake.notify_all();
    }
}

async fn session(conn: Connection, me: [u8; 32], (source, stages): (Source, Arc<Stages>), control: &Arc<Control>, guard: &Guards, budget: Arc<Budget>) -> Result<()> {
    let (mut tx, mut rx) = timeout(Duration::from_secs(10), conn.accept_bi()).await.context("viewer diam")??;
    let real = matches!(source, Source::Screen(_));
    let entered = authenticate(&conn, &mut tx, &mut rx, me, control, guard, real).await.and_then(|(name, from)| {
        let g = Guest { name, since: Instant::now(), from, conn: conn.clone() };
        control.enter(g.clone())?;
        Ok(g)
    });
    let guest = match entered {
        Ok(g) => g,
        Err(why) => {
            let _ = write_msg(&mut tx, &ToViewer::Rejected { reason: format!("{why:#}") }).await;
            let _ = tx.finish();
            // Beri waktu alasan penolakan sampai sebelum koneksi ditutup.
            let _ = timeout(Duration::from_secs(2), conn.closed()).await;
            return Err(why);
        }
    };
    let _timer = rf_media::FineTimer::start();
    // Juga layarnya: yang padam tidak bisa ditangkap.
    let _awake = Awake::new(true);
    let saved = control.saved(conn.remote_id());
    let name = guest.name.clone();

    let rtt = path(&conn).map_or(Duration::from_millis(50), |p| p.rtt);
    let start_bps = if rtt < Duration::from_millis(10) { 8_000_000 } else { 1_000_000 };
    budget.video.store(start_bps, Relaxed);
    let (to_viewer, mut messages) = mpsc::unbounded_channel();
    let live = Arc::new(Live {
        conn: conn.clone(), to_viewer, wake: Condvar::new(), want_key: AtomicBool::new(true), budget: budget.clone(),
        out: Mutex::new(Out { packets: Packetizer::new(120), pacer: Pacer::new(Instant::now()) }),
        sent: AtomicU64::new(0), stop: AtomicBool::new(false), screen: Mutex::new(RECT::default()), heard_us: AtomicU64::new(now_us()), #[cfg(windows)] away: AtomicBool::new(false),
    });
    let _stop = StopOnDrop(live.clone());
    let (ready_tx, ready_rx) = oneshot::channel();
    let l = live.clone();
    thread::Builder::new().name("video".into()).spawn(move || {
        if let Err(e) = video(&l, &source, &stages, ready_tx) {
            tracing::error!("video berhenti: {e:#}");
            l.conn.close(2u32.into(), b"video host gagal");
        }
    })?;
    let (width, height) = ready_rx.await.context("layar host tidak bisa dibuka")?;
    write_msg(&mut tx, &ToViewer::Accepted { width, height, saved }).await?;
    tracing::info!("terhubung, {width}x{height}, {}, {:.1} ms", path(&conn).map_or("?".into(), |p| p.route.to_string()), rtt.as_secs_f64() * 1000.0);
    let l = live.clone();
    thread::Builder::new().name("kirim".into()).spawn(move || sender(&l))?;

    let _writer = AbortOnDrop(tokio::spawn(async move {
        while let Some(m) = messages.recv().await { if write_msg(&mut tx, &m).await.is_err() { break; } }
    }));
    let (l, c) = (live.clone(), control.clone());
    let _input = AbortOnDrop(tokio::spawn(async move { let _ = inputs(&l, &c, guest, real).await; }));
    // Di layar login FalDesk berjalan sebagai sistem: file dan clipboard siapa pun tidak boleh disentuh.
    let staffed = !control.login_only();
    // Diminta viewer, dan hanya berlaku selama ada file yang dikirim dari sini.
    let rush = Arc::new(AtomicBool::new(false));
    let _files = staffed.then(|| AbortOnDrop(tokio::spawn(files::serve(Line { conn: conn.clone(), budget, clip: true, gifts: true, rush: rush.clone() }, control.clone(), name))));
    let mut told_access = None;
    let macs = wake::macs();

    // `before`: laju video sebelum mengalah pada file, untuk dipakai lagi sesudahnya.
    let (mut rate, mut before) = (RateController::new(start_bps), None);
    let (mut last, mut last_sent) = (Instant::now(), 0);
    let mut on = path(&conn).map(|p| { control.moved(); p.remote });
    loop {
        let m = read_msg::<ToHost>(&mut rx).await?;
        if live.silent() { live.want_key.store(true, Relaxed); }
        live.heard_us.store(now_us(), Relaxed);
        // Di Mac dan Wayland, mouse dan keyboard juga perlu izin sistemnya.
        let input = control.input() && permit::input();
        let access = (input, staffed && control.input() && clip::on(), control.dark(real));
        if told_access != Some(access) { told_access = Some(access); let _ = live.to_viewer.send(ToViewer::Access { input, text: true, files: staffed, clip: access.1, gifts: staffed, dark: access.2, macs: macs.clone(), rush: staffed }); }
        match m {
            ToHost::Nack { frame, missing } => {
                let mut o = live.out.lock().unwrap();
                let packets = o.packets.resend(frame, &missing);
                o.pacer.push_resend(packets);
                live.wake.notify_all();
            }
            // Keyframe yang masih antre sudah menjawab permintaan ini.
            ToHost::RequestKeyframe => if !live.out.lock().unwrap().pacer.key_queued() { live.want_key.store(true, Relaxed) },
            ToHost::Report { received, lost, bps: received_bps } => {
                let now = path(&conn);
                if let Some(p) = now.as_ref().filter(|p| on.as_ref() != Some(&p.remote)) {
                    tracing::info!("jalur sekarang {}, {:.1} ms", p.route, p.rtt.as_secs_f64() * 1000.0);
                    on = Some(p.remote.clone());
                    rate.path_changed();
                    control.moved();
                }
                let (sent, dt) = (live.sent.load(Relaxed), last.elapsed().as_secs_f64().max(0.05));
                let sample = Sample {
                    loss: lost as f32 / (received + lost).max(1) as f32,
                    rtt: now.map_or(rtt, |p| p.rtt),
                    sent_bps: ((sent - last_sent) as f64 * 8.0 / dt) as u32,
                    received_bps,
                };
                (last, last_sent) = (Instant::now(), sent);
                match (rush.load(Relaxed) && live.budget.files.load(Relaxed) > 0, before) {
                    (true, None) => before = Some(rate.bps()),
                    (false, Some(bps)) => (rate, before) = (RateController::new(bps), None),
                    _ => {}
                }
                let mut new = rate.update(sample, last);
                if let Some(bps) = before { new = rate.cap(RUSH_VIDEO).max(RUSH_FLOOR.0.min(bps / RUSH_FLOOR.1)); }
                live.budget.video.store(new, Relaxed);
                tracing::debug!("laju {} kbps, terkirim {} kbps, tiba {} kbps, rtt {:?}, loss {:.1}%", new / 1000, sample.sent_bps / 1000, received_bps / 1000, sample.rtt, sample.loss * 100.0);
            }
            ToHost::Rush(on) => rush.store(on, Relaxed),
            ToHost::PairStart { .. } | ToHost::PairConfirm { .. } | ToHost::Enter { .. } | ToHost::Wake { .. } => bail!("pesan pairing di tengah sesi"),
        }
    }
}

async fn authenticate(conn: &Connection, tx: &mut rf_net::SendStream, rx: &mut rf_net::RecvStream, me: [u8; 32], control: &Control, guard: &Guards, real: bool) -> Result<(String, System)> {
    const SLOW: &str = "pairing terlalu lama";
    const PATIENCE: Duration = Duration::from_secs(15);
    let first = timeout(PATIENCE, read_msg(rx)).await.context(SLOW)??;
    ensure!(control.open(), "PC ini sedang tidak menerima koneksi");
    if let ToHost::Wake { macs } = &first {
        ensure!(control.lets_in(conn.remote_id()), FORGOTTEN);
        wake::send(macs).await?;
        bail!(WOKEN);
    }
    ensure!(!real || permit::screen(), "{}", if cfg!(target_os = "linux") { "PC tujuan belum mengizinkan layarnya dibagikan. Buka FalDesk di sana untuk mengizinkannya" } else { "Mac tujuan belum memberi FalDesk izin Perekaman Layar" });
    // Sebelum orang di PC ini ditanya.
    control.room(conn.remote_id())?;
    match first {
        ToHost::PairStart { spake, password } => timeout(PATIENCE, with_pin(conn, tx, rx, me, control, guard, (spake, password))).await.context(SLOW)?,
        ToHost::Enter { name, ask, from } => Ok((without_pin(conn, control, guard, tidy(name), ask).await?, from)),
        _ => bail!("urutan pairing salah"),
    }
}

/// Kunci viewer sudah dibuktikan TLS, jadi cukup dicocokkan dengan yang dikenal.
async fn without_pin(conn: &Connection, control: &Control, guard: &Guards, name: String, ask: bool) -> Result<String> {
    if control.lets_in(conn.remote_id()) { return Ok(name); }
    ensure!(!control.login_only(), NOT_IN_YET);
    ensure!(ask, FORGOTTEN);
    drop(control.can_ask()?);
    if let Err(left) = guard.ask.lock().unwrap().begin(Instant::now()) { bail!("terlalu banyak permintaan, coba lagi dalam {} detik", left.as_secs() + 1); }
    control.ask(&name, conn).await?;
    guard.ask.lock().unwrap().success();
    Ok(name)
}

async fn with_pin(conn: &Connection, tx: &mut rf_net::SendStream, rx: &mut rf_net::RecvStream, me: [u8; 32], control: &Control, guard: &Guards, (spake, password): (Vec<u8>, bool)) -> Result<(String, System)> {
    let secret = if password { control.password().context(NO_PASSWORD)? } else { ensure!(!control.login_only(), NOT_IN_YET); control.pin() };
    if let Err(left) = guard.pin.lock().unwrap().begin(Instant::now()) { bail!("terlalu banyak PIN atau password salah, coba lagi dalam {} detik", left.as_secs() + 1); }
    let (s, reply) = pair::start(&secret, *conn.remote_id().as_bytes(), me, true);
    let proof = s.finish(&spake)?;
    write_msg(tx, &ToViewer::PairReply { spake: reply, mac: proof.mac(true) }).await?;
    let ToHost::PairConfirm { mac, name, save, from } = read_msg(rx).await? else { bail!("urutan pairing salah") };
    ensure!(proof.verify(&mac, false), WRONG_PIN);
    guard.pin.lock().unwrap().success();
    let name = tidy(name);
    // Di layar login tidak ada yang bisa disimpan, jadi jangan dijanjikan.
    if save && !control.login_only() { control.save(&name, conn.remote_id()); }
    Ok((name, from))
}

/// Nama datang dari PC lain: batasi panjangnya dan buang karakter kontrol, juga
/// yang bisa membalik arah tulisan di kartu izin.
fn tidy(name: String) -> String {
    let name: String = name.chars().filter(|c| !hidden(*c)).take(40).collect();
    if name.trim().is_empty() { "PC tanpa nama".into() } else { name.trim().into() }
}

/// Melepas yang ditahan pembantu saat sesinya berakhir.
#[cfg(windows)]
struct LetGo;
#[cfg(windows)]
impl Drop for LetGo { fn drop(&mut self) { agent::click(Input::ReleaseAll, RECT::default()); } }

async fn inputs(live: &Live, control: &Arc<Control>, guest: Guest, real: bool) -> Result<()> {
    let mut rx = live.conn.accept_uni().await?;
    // Membaca pesan tidak boleh dibatalkan di tengah, jadi punya task sendiri.
    let (tx, mut queue) = mpsc::unbounded_channel::<Input>();
    let _reader = AbortOnDrop(tokio::spawn(async move {
        while let Ok(i) = read_msg(&mut rx).await { if tx.send(i).is_err() { break; } }
    }));
    // Saat task ini berakhir, Injector di-drop dan melepas semua tombol.
    let mut inj = Injector::new(*live.screen.lock().unwrap());
    // Untuk mencoba viewer tanpa menggerakkan mouse dan keyboard PC ini.
    #[cfg(debug_assertions)]
    if std::env::var_os("RF_INPUT_LOG").is_some() {
        while let Some(i) = queue.recv().await {
            println!("input {i:?}");
            if let Input::Dark(on) = i { control.darken(&guest, on, real)?; }
        }
        return Ok(());
    }
    #[cfg(windows)]
    let (mut was_far, _tidy) = (false, LetGo);
    loop {
        let next = timeout(Duration::from_millis(100), queue.recv()).await;
        #[cfg(windows)]
        {
            let (far, area) = (live.away.load(Relaxed) || real && agent::here(), *live.screen.lock().unwrap());
            // Yang ditekan lewat satu jalan tidak boleh tersangkut saat berpindah.
            if std::mem::replace(&mut was_far, far) != far { inj.apply(Input::ReleaseAll); agent::click(Input::ReleaseAll, area); }
            if far {
                match &next {
                    Ok(Some(Input::Dark(_))) => {}
                    Ok(Some(i)) if control.input() => { agent::click(*i, area); continue; }
                    Ok(None) => return Ok(()),
                    _ => { if next.is_ok() || live.silent() || !control.input() { agent::click(Input::ReleaseAll, area); } continue; }
                }
            }
        }
        match next {
            // Izin dicabut di tengah sesi: lepaskan juga yang sedang ditahan.
            Ok(Some(_)) if !control.input() => inj.apply(Input::ReleaseAll),
            Ok(Some(Input::Dark(on))) => if let Err(e) = control.darken(&guest, on, real) { tracing::warn!("layar hitam: {e:#}"); },
            Ok(Some(i)) => {
                inj.set_screen(*live.screen.lock().unwrap());
                inj.apply(i);
            }
            Ok(None) => return Ok(()),
            // Viewer lenyap mendadak: jangan tunggu koneksi dinyatakan mati,
            // Ctrl atau tombol mouse yang tersangkut bisa merusak.
            Err(_) => if live.silent() || !control.input() { inj.apply(Input::ReleaseAll) },
        }
    }
}

fn sender(live: &Live) {
    let mut told = None;
    while !live.stopped() {
        let mut o = live.out.lock().unwrap();
        if live.silent() { o.pacer.clear(); told = o.packets.head(); }
        let batch = o.pacer.take(Instant::now(), live.bps());
        let (empty, head) = (o.pacer.is_empty(), o.packets.head());
        live.budget.backlog.store(o.pacer.queued_bytes() as u32, Relaxed);
        if batch.is_empty() && empty && told == head {
            drop(live.wake.wait_timeout(o, Duration::from_millis(100)));
            continue;
        }
        drop(o);
        for p in batch {
            live.sent.fetch_add(p.len() as u64, Relaxed);
            if let Err(e) = live.conn.send_datagram(p) { tracing::debug!("datagram gagal: {e}"); }
        }
        if empty && told != head {
            told = head;
            if let Some(frame) = head { let _ = live.to_viewer.send(ToViewer::Head { frame }); }
        }
        thread::sleep(Duration::from_millis(1));
    }
    live.budget.backlog.store(0, Relaxed);
}

/// Layar yang ditangkap sendiri.
pub(crate) enum Own { Screen(Capture), Synth(Synth, #[cfg_attr(not(all(test, windows)), allow(dead_code))] Duration) }

/// Untuk pengujian: layar tiruan dengan lama gulir ini sedang "terkunci".
#[cfg(all(test, windows))]
pub(crate) static LOCKED: Mutex<Option<Duration>> = Mutex::new(None);

impl Own {
    pub fn new(s: &Source) -> Result<(Gpu, Self)> {
        Ok(match s {
            Source::Screen(i) => { let (g, c) = Capture::open(*i)?; (g, Self::Screen(c)) }
            Source::Synthetic(d) => { let (g, s) = Synth::open(*d)?; (g, Self::Synth(s, *d)) }
        })
    }
    pub fn size(&self) -> (u32, u32) { match self { Self::Screen(c) => c.size(), Self::Synth(..) => rf_media::synth::SIZE } }
    pub fn texture(&self) -> &Texture { match self { Self::Screen(c) => c.texture(), Self::Synth(s, _) => s.texture() } }
    pub fn area(&self) -> Result<RECT> { match self { Self::Screen(c) => c.desktop_rect(), Self::Synth(..) => Ok(RECT::default()) } }
    pub fn grab(&mut self, g: &Gpu, t: Duration) -> Result<Grab> { match self { Self::Screen(c) => c.grab(g, t), Self::Synth(s, _) => s.grab(g, t) } }
    #[cfg(all(windows, not(soft)))]
    pub fn blocked(&self) -> bool { matches!(self, Self::Screen(c) if c.blocked()) }

    /// Yang tampil sekarang tidak terbuka untuk proses ini.
    #[cfg(windows)]
    fn away(&self) -> bool {
        match self {
            Self::Screen(c) => c.blocked() && desktop::away(),
            #[cfg(test)]
            Self::Synth(_, d) => *LOCKED.lock().unwrap() == Some(*d),
            #[cfg(not(test))]
            Self::Synth(..) => false,
        }
    }
}

/// Layar yang dikirim: milik sendiri, atau lewat pembantu selama layar kunci,
/// layar login, atau UAC sedang tampil.
struct Open {
    own: Own,
    #[cfg(windows)]
    far: Option<Far>,
    #[cfg(windows)]
    checked: Instant,
    #[cfg(windows)]
    monitor: usize,
    /// Ukuran gambar terakhir yang diberikan.
    size: (u32, u32),
}

impl Open {
    fn new(s: &Source) -> Result<(Gpu, Self)> {
        let (gpu, own) = Own::new(s)?;
        let size = own.size();
        Ok((gpu, Self { own, #[cfg(windows)] far: None, #[cfg(windows)] checked: Instant::now(), #[cfg(windows)] monitor: match s { Source::Screen(i) => *i, Source::Synthetic(_) => 0 }, size }))
    }

    fn area(&self) -> Result<RECT> { self.own.area() }

    #[cfg(windows)]
    fn texture(&self) -> &Texture { self.far.as_ref().and_then(Far::picture).map_or_else(|| self.own.texture(), |p| p.0) }
    #[cfg(not(windows))]
    fn texture(&self) -> &Texture { self.own.texture() }

    /// Yang tampil sekarang hanya bisa diklik lewat pembantu.
    #[cfg(windows)]
    fn away(&self) -> bool { self.far.is_some() }

    #[cfg(not(windows))]
    fn grab(&mut self, g: &Gpu, t: Duration) -> Result<Grab> {
        let r = self.own.grab(g, t)?;
        self.size = self.own.size();
        Ok(r)
    }

    #[cfg(windows)]
    fn grab(&mut self, g: &Gpu, t: Duration) -> Result<Grab> {
        const OFTEN: Duration = Duration::from_millis(150);
        let mut back = false;
        if self.far.is_some() && self.checked.elapsed() > OFTEN {
            self.checked = Instant::now();
            if !self.own.away() || self.far.as_ref().is_some_and(Far::gone) { self.far = None; back = true; }
        } else if self.far.is_none() && self.own.away() {
            self.far = Far::open(self.monitor);
        }
        let mut r = match &mut self.far { Some(f) => f.grab(g, t)?, None => self.own.grab(g, t)? };
        // Layar yang diam selama terkunci tidak mengabarkan apa pun saat kembali.
        if back && r == Grab::Same { r = Grab::New; }
        if r == Grab::Same { return Ok(r); }
        let size = self.far.as_ref().and_then(Far::picture).map_or_else(|| self.own.size(), |p| p.1);
        Ok(if std::mem::replace(&mut self.size, size) == size { Grab::New } else { Grab::Resized })
    }
}

/// Layar yang sama untuk semua tamu. Windows hanya mengizinkan satu tangkapan per
/// monitor di satu proses, jadi tangkapannya, beserta GPU-nya, dipakai bersama; encoder
/// dan lajunya tetap milik tiap tamu. Siapa pun yang lebih dulu butuh gambar yang
/// menangkapnya, dan yang lain ikut dikabari, jadi tidak ada thread tambahan.
#[cfg(all(windows, not(soft)))]
mod stage {
    use super::*;
    use std::sync::Weak;

    #[derive(Default)]
    pub struct Stages(Mutex<Weak<Stage>>);

    struct Stage { gpu: Gpu, open: Mutex<Open>, now: Mutex<Now>, news: Condvar }
    // SAFETY: device dan context D3D11-nya dilindungi `SetMultithreadProtected`, semua thread yang
    // memakainya ada di apartemen COM yang sama (MTA), dan `Open` hanya disentuh selagi dikunci.
    unsafe impl Send for Stage {}
    unsafe impl Sync for Stage {}

    /// `turn` naik tiap ada gambar baru. `busy`: ada yang sedang menangkap. `dead`: GPU-nya
    /// gagal, dan semua harus membuka yang baru.
    struct Now { turn: u64, busy: bool, dead: bool, pic: Texture, size: (u32, u32), area: RECT, away: bool }

    /// Melepas giliran menangkap, juga bila tangkapannya panik.
    struct Turn<'a>(&'a Stage, bool);
    impl Drop for Turn<'_> {
        fn drop(&mut self) {
            let mut n = self.0.now.lock().unwrap();
            (n.busy, n.dead) = (false, n.dead || !self.1);
            self.0.news.notify_all();
        }
    }

    impl Stage {
        fn open(s: &Source) -> Result<Self> {
            let (gpu, open) = Open::new(s)?;
            let now = Now { turn: 0, busy: false, dead: false, pic: open.texture().clone(), size: open.size, area: open.area()?, away: false };
            Ok(Self { gpu, open: Mutex::new(open), now: Mutex::new(now), news: Condvar::new() })
        }

        fn take(&self, t: Duration) -> Result<()> {
            let mut turn = Turn(self, false);
            let mut open = self.open.lock().unwrap();
            let got = open.grab(&self.gpu, t)?;
            let area = if got == Grab::Resized { Some(open.area()?) } else { None };
            let mut n = self.now.lock().unwrap();
            n.away = open.away();
            if got != Grab::Same { (n.turn, n.pic, n.size) = (n.turn + 1, open.texture().clone(), open.size); }
            if let Some(a) = area { n.area = a; }
            drop(n);
            turn.1 = true;
            Ok(())
        }
    }

    /// Layar itu dari sisi satu tamu.
    pub struct View { stage: Arc<Stage>, seen: u64, pic: Texture, size: (u32, u32), area: RECT, away: bool }

    impl View {
        pub fn new(s: &Source, all: &Stages) -> Result<(Gpu, Self)> {
            let mut here = all.0.lock().unwrap_or_else(|e| e.into_inner());
            let stage = match here.upgrade().filter(|s| !s.now.lock().unwrap().dead) {
                Some(s) => s,
                None => { let s = Arc::new(Stage::open(s)?); *here = Arc::downgrade(&s); s }
            };
            let n = stage.now.lock().unwrap();
            let me = Self { seen: 0, pic: n.pic.clone(), size: n.size, area: n.area, away: n.away, stage: stage.clone() };
            drop(n);
            Ok((stage.gpu.clone(), me))
        }

        pub fn size(&self) -> (u32, u32) { self.size }
        pub fn area(&self) -> Result<RECT> { Ok(self.area) }
        pub fn texture(&self) -> &Texture { &self.pic }
        pub fn away(&self) -> bool { self.away }

        pub fn grab(&mut self, _: &Gpu, t: Duration) -> Result<Grab> {
            let stage = self.stage.clone();
            let mut n = stage.now.lock().unwrap();
            if n.turn == self.seen && !n.dead {
                if n.busy { n = stage.news.wait_timeout_while(n, t, |n| n.busy && n.turn == self.seen).unwrap().0; }
                else { n.busy = true; drop(n); stage.take(t)?; n = stage.now.lock().unwrap(); }
            }
            ensure!(!n.dead, "tangkapan layar berhenti");
            self.away = n.away;
            if n.turn == self.seen { return Ok(Grab::Same); }
            (self.seen, self.pic, self.area) = (n.turn, n.pic.clone(), n.area);
            Ok(if std::mem::replace(&mut self.size, n.size) == n.size { Grab::New } else { Grab::Resized })
        }
    }
}

/// Di sistem lain tiap tamu punya tangkapannya sendiri.
#[cfg(not(all(windows, not(soft))))]
mod stage {
    use super::*;

    #[derive(Default)]
    pub struct Stages;
    pub struct View(Open);

    impl View {
        pub fn new(s: &Source, _: &Stages) -> Result<(Gpu, Self)> { let (g, o) = Open::new(s)?; Ok((g, Self(o))) }
        pub fn size(&self) -> (u32, u32) { self.0.size }
        pub fn area(&self) -> Result<RECT> { self.0.area() }
        pub fn texture(&self) -> &Texture { self.0.texture() }
        #[cfg(windows)]
        pub fn away(&self) -> bool { self.0.away() }
        pub fn grab(&mut self, g: &Gpu, t: Duration) -> Result<Grab> { self.0.grab(g, t) }
    }
}
use stage::{Stages, View};

fn video(live: &Live, source: &Source, stages: &Stages, ready: oneshot::Sender<(u32, u32)>) -> Result<()> {
    rf_media::init_thread()?;
    let (mut ready, mut fails) = (Some(ready), 0);
    loop {
        let began = Instant::now();
        let Err(e) = stream(live, source, stages, &mut ready) else { return Ok(()) };
        // Driver yang di-reset pulih sendiri; hanya kegagalan beruntun yang fatal.
        fails = if began.elapsed() > Duration::from_secs(10) { 1 } else { fails + 1 };
        if fails >= 10 || live.stopped() { return Err(e); }
        tracing::warn!("video dimulai ulang: {e:#}");
        thread::sleep(Duration::from_millis(300));
    }
}

fn stream(live: &Live, source: &Source, stages: &Stages, ready: &mut Option<oneshot::Sender<(u32, u32)>>) -> Result<()> {
    let (gpu, mut src) = View::new(source, stages)?;
    let mut pipe = Pipeline::new(&gpu, src.size(), live.bps())?;
    tracing::info!("encoder {}", pipe.describe());
    let mut announce = |size: (u32, u32), area: RECT| {
        *live.screen.lock().unwrap() = area;
        live.want_key.store(true, Relaxed);
        match ready.take() {
            Some(r) => { let _ = r.send(size); }
            None => { let _ = live.to_viewer.send(ToViewer::Resized { width: size.0, height: size.1 }); }
        }
    };
    announce(pipe.size(), src.area()?);

    // `blank`: belum ada layar yang tertangkap, jadi jangan kirim layar hitam.
    let (mut dirty, mut next, mut opening, mut blank) = (false, Instant::now(), true, true);
    while !live.stopped() {
        if live.silent() { thread::sleep(Duration::from_millis(10)); continue; }
        let bps = live.bps();
        let fps = pipe.fps(bps);
        if let Some(d) = next.checked_duration_since(Instant::now()) { thread::sleep(d); }
        let idle = blank || (!dirty && pipe.sharp());
        match src.grab(&gpu, if idle { Duration::from_millis(20) } else { Duration::ZERO })? {
            Grab::Same => {}
            Grab::New => dirty = true,
            Grab::Resized => {
                pipe = Pipeline::new(&gpu, src.size(), bps)?;
                announce(pipe.size(), src.area()?);
                dirty = true;
            }
        }
        #[cfg(windows)]
        live.away.store(src.away(), Relaxed);
        blank &= !dirty;
        if blank { continue; }
        let key = live.want_key.load(Relaxed);
        if !dirty && pipe.sharp() && !key { continue; }
        // Jaringan belum sempat mengirim yang lama: lewati, jangan menumpuk delay.
        if !key && live.out.lock().unwrap().pacer.drain_time(bps) > MAX_QUEUE { thread::sleep(Duration::from_millis(2)); continue; }

        let (began, ts) = (Instant::now(), now_us());
        live.want_key.store(false, Relaxed);
        // Kapasitas belum diketahui: gambar pertama dibuat kecil supaya cepat muncul.
        let room = if std::mem::take(&mut opening) { bps / 2 } else { bps };
        let out = pipe.encode(src.texture(), ts, key, room, fps, std::mem::take(&mut dirty))?;
        let max = live.conn.max_datagram_size().context("jaringan tidak mendukung datagram")?;
        for e in &out {
            let mut o = live.out.lock().unwrap();
            let Out { packets, pacer } = &mut *o;
            pacer.push_frame(packets.packetize(&e.data, e.key, ts, max).context("frame terlalu besar")?, e.key);
            live.wake.notify_all();
        }
        next = began + Duration::from_secs(1) / fps;
    }
    Ok(())
}
