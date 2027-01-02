//! Sisi pengendali: menyambung (dan menyambung ulang), menyusun frame, menampilkan.
use crate::control::{ASK_TIME, CLOSE_KICKED, CLOSE_REPLACED};
use crate::words::{TOO_OLD, WRONG_PASSWORD, WRONG_PIN};
use anyhow::{Context, Result, anyhow, bail};
use rf_net::{AbortOnDrop, Connection, EndpointAddr, Node, Route, can_enter, pair, path, read_msg, write_msg};
use rf_proto::msg::{Input, Mac, System, ToHost, ToViewer};
use rf_proto::video::{Feedback, Frame, Reassembler};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};

pub enum Show { Size(u32, u32), Frame(Frame) }

/// Antrean ke penampil, dua detik video. Penampil yang macet tidak boleh menghabiskan RAM.
pub const SHOW_QUEUE: usize = 120;

#[derive(Debug, Clone)]
pub enum Status { Connecting, Connected { size: (u32, u32), /** Login tersimpan di host. */ saved: bool }, Access { input: bool, text: bool, files: bool, clip: bool, /** Monitor host sedang hitam atau tidak; `None` bila tidak bisa. */ dark: Option<bool>, /** Untuk membangunkan host nanti. */ macs: Vec<Mac>, /** Host bisa mendahulukan file. */ rush: bool }, Live { rtt: Duration, route: Route }, Lost(String) }

/// Penolakan yang tidak akan berubah dengan mencoba lagi, misalnya PIN salah.
#[derive(Debug)]
pub struct Refused(pub String);
impl std::fmt::Display for Refused { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str(&self.0) } }
impl std::error::Error for Refused {}

#[derive(Clone, Default)]
pub struct Shared {
    /// Decoder gagal dan butuh keyframe.
    pub need_key: Arc<AtomicBool>,
    pub key_requests: Arc<AtomicU32>,
    /// Sambungan yang sedang hidup, bila host mengenal transfer file.
    pub link: tokio::sync::watch::Sender<Option<crate::files::Line>>,
    /// Transfer file didahulukan daripada layar, selama sesi ini.
    pub rush: Arc<AtomicBool>,
}

/// Cara masuk ke PC tujuan.
#[derive(Clone)]
pub enum Pass {
    /// `save`: minta login disimpan di sana, supaya berikutnya cukup `Saved`.
    Pin { pin: String, save: bool },
    /// Password permanen yang dibuat di PC tujuan. `save` seperti pada `Pin`.
    Password { password: String, save: bool },
    /// Orang di sana yang mengizinkan.
    Ask,
    Saved,
}

impl Pass {
    /// Login yang disimpan host boleh dipakai lagi lain kali.
    pub fn keeps(&self) -> bool { !matches!(self, Self::Pin { save: false, .. } | Self::Password { save: false, .. }) }
}

/// Yang dituju, dan nama PC ini untuk ditampilkan di sana.
#[derive(Clone)]
pub struct Target { pub addr: EndpointAddr, pub pass: Pass, pub me: String }

/// Berjalan sampai jendela ditutup (`input` habis) atau ditolak host.
pub async fn run(node: &Node, to: &Target, show: SyncSender<Show>, shared: Shared,
                 input: &mut UnboundedReceiver<Input>, status: impl Fn(Status)) -> Result<()> {
    let _timer = rf_media::FineTimer::start();
    let mut to = to.clone();
    loop {
        status(Status::Connecting);
        let e = match session(node, &mut to, &show, &shared, input, &status).await {
            Ok(()) => return Ok(()),
            Err(e) if e.is::<Refused>() => return Err(e),
            Err(e) => e,
        };
        status(Status::Lost(format!("{e:#}")));
        // Input selama terputus dibuang, jangan sampai dimainkan ulang belakangan.
        while input.try_recv().is_ok() {}
        if input.is_closed() { return Ok(()); }
        sleep(Duration::from_millis(500)).await;
    }
}

async fn session(node: &Node, to: &mut Target, show: &SyncSender<Show>, shared: &Shared,
                 input: &mut UnboundedReceiver<Input>, status: &impl Fn(Status)) -> Result<()> {
    let conn = timeout(Duration::from_secs(6), node.connect(to.addr.clone())).await.context("host tidak menjawab")??;
    let r = stream(node, &conn, to, show, shared, input, status).await;
    // Dibaca sebelum menutup: penutupan dari sini menimpa alasan dari host.
    let why = conn.close_reason();
    conn.close(0u32.into(), b"selesai");
    shared.link.send_replace(None);
    if let Some(rf_net::ConnectionError::ApplicationClosed(c)) = why {
        if c.error_code == CLOSE_REPLACED.into() { return Err(Refused("Sesi diambil alih PC lain.".into()).into()); }
        if c.error_code == CLOSE_KICKED.into() { return Err(Refused("Sesi diakhiri oleh PC tujuan.".into()).into()); }
    }
    r
}

async fn stream(node: &Node, conn: &Connection, to: &mut Target, show: &SyncSender<Show>, shared: &Shared,
                input: &mut UnboundedReceiver<Input>, status: &impl Fn(Status)) -> Result<()> {
    let (mut tx, mut rx) = conn.open_bi().await?;
    // Orang di sana butuh waktu untuk menjawab.
    let patience = Duration::from_secs(20) + if matches!(to.pass, Pass::Ask) { ASK_TIME } else { Duration::ZERO };
    let (width, height, saved) = timeout(patience, async {
        let host = *conn.remote_id().as_bytes();
        let (secret, save, password) = match &to.pass {
            Pass::Pin { pin, save } => (pin.clone(), *save, false),
            Pass::Password { password, save } => { let p = password.clone(); (tokio::task::spawn_blocking(move || pair::stretch(&p, &host)).await??, *save, true) }
            Pass::Ask | Pass::Saved => {
                if !can_enter(conn) { return Err(Refused(TOO_OLD.into()).into()); }
                write_msg(&mut tx, &ToHost::Enter { name: to.me.clone(), ask: matches!(to.pass, Pass::Ask), from: System::THIS }).await?;
                return accepted(&mut rx).await;
            }
        };
        let (s, spake) = pair::start(&secret, *node.endpoint.id().as_bytes(), host, false);
        write_msg(&mut tx, &ToHost::PairStart { spake, password }).await?;
        let proof = match read_msg(&mut rx).await? {
            ToViewer::PairReply { spake, mac } => {
                let p = s.finish(&spake)?;
                // Host palsu tidak tahu PIN, jadi berhenti sebelum mengirim apa pun.
                if !p.verify(&mac, true) { return Err(Refused(if password { WRONG_PASSWORD } else { WRONG_PIN }.into()).into()); }
                p
            }
            ToViewer::Rejected { reason } => return Err(Refused(reason).into()),
            m => bail!("balasan pairing tak terduga: {m:?}"),
        };
        write_msg(&mut tx, &ToHost::PairConfirm { mac: proof.mac(false), name: to.me.clone(), save, from: System::THIS }).await?;
        accepted(&mut rx).await
    }).await.context("pairing terlalu lama")??;
    // Menyambung ulang tidak boleh bertanya atau menyimpan lagi.
    match &mut to.pass { Pass::Pin { save, .. } | Pass::Password { save, .. } => *save = false, p => *p = Pass::Saved }
    let gone = || anyhow!("penampil berhenti");
    show.try_send(Show::Size(width, height)).map_err(|_| gone())?;
    status(Status::Connected { size: (width, height), saved });
    // Hanya menonton atau menunggu file besar tidak dihitung sebagai pemakaian. Android menjaga layarnya sendiri.
    #[cfg(not(target_os = "android"))]
    let _awake = rf_media::awake::Awake::new(false);

    let mut keys = conn.open_uni().await?;
    keys.set_priority(10)?;
    // Membaca pesan tidak boleh dibatalkan di tengah, jadi punya task sendiri.
    let (ctl_tx, mut ctl) = unbounded_channel();
    let reader = tokio::spawn(async move { while let Ok(m) = read_msg::<ToViewer>(&mut rx).await { if ctl_tx.send(m).is_err() { break; } } });
    let _reader = AbortOnDrop(reader);

    let mut asm = Reassembler::new(Instant::now());
    let (mut tick, mut report) = (interval(Duration::from_millis(5)), interval(Duration::from_millis(200)));
    for t in [&mut tick, &mut report] { t.set_missed_tick_behavior(MissedTickBehavior::Delay); }
    let (mut last_need, mut reported, mut bytes) = (Instant::now(), Instant::now(), 0usize);
    // Ada frame yang dibuang, jadi berikutnya harus mulai dari keyframe.
    let mut skipping = false;
    let budget = node.budget.open();
    // Yang terakhir diketahui host; `None` bila ia tidak mengenalnya.
    let mut rushed = None;
    loop {
        tokio::select! {
            d = conn.read_datagram() => {
                let d = d?;
                bytes += d.len();
                asm.insert(d, Instant::now());
                while let Some(f) = asm.pop() {
                    skipping &= !f.key;
                    if skipping { continue; }
                    match show.try_send(Show::Frame(f)) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) => { skipping = true; shared.need_key.store(true, Relaxed); }
                        Err(TrySendError::Disconnected(_)) => return Err(gone()),
                    }
                }
            }
            // Layar diam: tidak ada yang ditunggu, jadi tidak perlu bangun 200 kali per detik.
            _ = tick.tick(), if !asm.is_idle() || shared.need_key.load(Relaxed) => {
                let rtt = path(conn).map_or(Duration::from_millis(50), |p| p.rtt);
                let mut fb = asm.poll(Instant::now(), rtt);
                if last_need.elapsed() > Duration::from_millis(500) && shared.need_key.swap(false, Relaxed) {
                    last_need = Instant::now();
                    fb.push(Feedback::RequestKeyframe);
                }
                for f in fb {
                    let m = match f {
                        Feedback::Nack { frame, missing } => ToHost::Nack { frame, missing },
                        Feedback::RequestKeyframe => { shared.key_requests.fetch_add(1, Relaxed); ToHost::RequestKeyframe }
                    };
                    write_msg(&mut tx, &m).await?;
                }
            }
            _ = report.tick() => {
                let (received, lost) = asm.take_stats();
                let bps = (std::mem::take(&mut bytes) as f64 * 8.0 / reported.elapsed().as_secs_f64().max(0.05)) as u32;
                reported = Instant::now();
                write_msg(&mut tx, &ToHost::Report { received, lost, bps }).await?;
                // Ikut laporan, jadi pilihannya juga sampai lagi setelah menyambung ulang.
                let rush = shared.rush.load(Relaxed);
                if rushed.is_some_and(|r| r != rush) { rushed = Some(rush); write_msg(&mut tx, &ToHost::Rush(rush)).await?; }
                if let Some(p) = path(conn) { status(Status::Live { rtt: p.rtt, route: p.route }); }
            }
            m = ctl.recv() => match m {
                Some(ToViewer::Head { frame }) => asm.note_head(frame, Instant::now()),
                Some(ToViewer::Resized { width, height }) => show.try_send(Show::Size(width, height)).map_err(|_| gone())?,
                Some(ToViewer::Access { input, text, files, clip, gifts, dark, macs, rush }) => {
                    if rush && rushed.is_none() { rushed = Some(false); }
                    if files && !shared.link.borrow().as_ref().is_some_and(|l| l.clip == clip) { shared.link.send_replace(Some(crate::files::Line { conn: conn.clone(), budget: budget.clone(), clip, gifts, rush: shared.rush.clone() })); }
                    status(Status::Access { input, text, files, clip, dark, macs, rush });
                }
                Some(m) => tracing::debug!("pesan diabaikan: {m:?}"),
                None => return Err(conn.close_reason().map_or_else(|| anyhow!("host berhenti mengirim"), Into::into)),
            },
            i = input.recv() => {
                let Some(first) = i else { return Ok(()) };
                let mut batch = vec![first];
                while let Ok(n) = input.try_recv() {
                    // Gerakan beruntun cukup posisi terakhirnya.
                    if matches!((batch.last(), &n), (Some(Input::MouseMove { .. }), Input::MouseMove { .. })) { batch.pop(); }
                    batch.push(n);
                }
                for n in batch { write_msg(&mut keys, &n).await?; }
            }
        }
    }
}

async fn accepted(rx: &mut rf_net::RecvStream) -> Result<(u32, u32, bool)> {
    match read_msg(rx).await? {
        ToViewer::Accepted { width, height, saved } => Ok((width, height, saved)),
        ToViewer::Rejected { reason } => Err(anyhow!(Refused(reason))),
        m => bail!("balasan pairing tak terduga: {m:?}"),
    }
}
