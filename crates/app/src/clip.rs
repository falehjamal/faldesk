//! Salin-tempel antar komputer, lewat sambungan sesi yang sama dengan transfer
//! file. Semua alirannya dibuka viewer; host hanya menjawab. Isinya hanya berpindah
//! selama jendela sesinya dipakai, jadi sesi di latar belakang tidak menimpa apa pun.
use crate::files::{Line, Out, Pace, REPORT, REPORT_BYTES, hear};
use anyhow::{Context, Result, bail, ensure};
use rf_net::{RecvStream, read_msg, write_msg};
use rf_proto::files::{Clip, Errand, Kind, Receipt};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::block_in_place;
use tokio::time::{sleep, timeout};

/// Melihat apakah ada yang baru disalin; hanya membandingkan satu angka.
const TICK: Duration = Duration::from_millis(200);
/// Orang sering pindah jendela tepat setelah menyalin di host, jadi yang datang
/// sebentar kemudian masih diterima.
const GRACE: Duration = Duration::from_secs(2);
/// Yang sekecil ini langsung dikirim, tanpa menunggu giliran di belakang video.
const SMALL: usize = 16 * 1024;

static ON: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(true));

/// Berlaku untuk semua sesi di komputer ini, sebagai host maupun viewer.
pub fn set_on(on: bool) { ON.send_if_modified(|o| std::mem::replace(o, on) != on); }
pub fn on() -> bool { *ON.borrow() }

fn limit(k: Kind) -> usize { match k { Kind::Text => 4 << 20, Kind::Image => 32 << 20 } }

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Content { pub kind: Kind, pub data: Vec<u8> }

impl Content {
    fn mark(&self) -> u64 { let mut h = DefaultHasher::new(); self.hash(&mut h); h.finish() }
    fn head(&self) -> Clip { Clip { kind: self.kind, bytes: self.data.len() as u32 } }
}

pub trait Board: Send + Sync {
    /// Berubah setiap kali ada yang menyalin.
    fn count(&self) -> u64;
    /// `None` bila tidak ada yang boleh dibagikan. Galat berarti coba lagi nanti.
    fn read(&self) -> Result<Option<Content>>;
    fn put(&self, c: &Content) -> Result<()>;
}

/// Clipboard sungguhan.
#[cfg(not(target_os = "android"))]
pub struct System;
#[cfg(not(target_os = "android"))]
impl Board for System {
    fn count(&self) -> u64 { rf_media::clip::count() }
    fn read(&self) -> Result<Option<Content>> { Ok(rf_media::clip::read()?.map(|(kind, data)| Content { kind, data })) }
    fn put(&self, c: &Content) -> Result<()> { rf_media::clip::write(c.kind, &c.data) }
}

/// Clipboard di satu ujung sesi, dan yang terakhir diketahui kedua ujungnya: hitungan
/// serta isinya. Tanpa itu, yang baru diterima akan dikirim balik tanpa henti.
pub struct Side { board: Arc<dyn Board>, known: Mutex<(Option<u64>, u64)> }

impl Side {
    pub fn new(board: Arc<dyn Board>) -> Self { Self { board, known: Mutex::default() } }

    /// Yang ada sekarang tidak perlu dikirim.
    #[cfg(not(target_os = "android"))]
    fn skip(&self) { if let Ok(mut k) = self.known.try_lock() { k.0 = Some(self.board.count()); } }

    /// Ada yang disalin sejak terakhir dilihat. Tidak pernah menunggu: bila sedang
    /// dipakai memasang kiriman, jawabannya belum.
    fn changed(&self) -> bool { self.known.try_lock().is_ok_and(|k| k.0 != Some(self.board.count())) }

    /// Salinan yang belum diketahui ujung seberang.
    fn news(&self) -> Option<Content> {
        if !self.changed() { return None; }
        block_in_place(|| {
            let mut k = self.known.lock().unwrap();
            // Dihitung sebelum dibaca, jadi yang disalin di tengahnya akan dibaca lagi.
            let count = self.board.count();
            let c = self.board.read().inspect_err(|e| tracing::debug!("clipboard sedang dipakai: {e:#}")).ok()?;
            k.0 = Some(count);
            let c = c.filter(|c| !c.data.is_empty() && c.data.len() <= limit(c.kind))?;
            let mark = c.mark();
            (std::mem::replace(&mut k.1, mark) != mark).then_some(c)
        })
    }

    fn put(&self, c: &Content) -> Result<()> {
        block_in_place(|| {
            let mut k = self.known.lock().unwrap();
            self.board.put(c)?;
            *k = (Some(self.board.count()), c.mark());
            Ok(())
        })
    }
}

/// Kiriman yang terhenti di tengah jalan, apa pun sebabnya, dikirim lagi nanti.
struct Trip<'a> { side: &'a Side, over: bool }
impl Drop for Trip<'_> { fn drop(&mut self) { if !self.over { *self.side.known.lock().unwrap() = (None, 0); } } }

/// Mengirim isinya, lalu menunggu sampai bisa ditempel di seberang. Yang besar hanya
/// memakai sisa jaringan, dan ditinggalkan bila `stale`.
async fn send(line: &Line, out: &mut Out, rx: RecvStream, data: &[u8], stale: impl Fn() -> bool) -> Result<()> {
    let (mut heard, _reader) = hear(rx);
    let mut pace = Pace::new(line, heard.clone(), 0, data.len() as u64, &|_, _, _| {});
    let mut left = data;
    if data.len() > SMALL { out.tx.set_priority(-10)?; }
    while !left.is_empty() {
        ensure!(!stale(), "digantikan salinan yang lebih baru");
        let n = if data.len() > SMALL { let n = pace.portion(left.len() as u64); pace.wait(n, "").await?; n } else { left.len() };
        out.tx.write_all(&left[..n]).await?;
        left = &left[n..];
    }
    out.finish();
    match &heard.wait_for(|h| h.end.is_some()).await.context("terputus")?.end { Some(Err(e)) => bail!("{e}"), _ => Ok(()) }
}

/// Menerima yang dikirim `send`, dan memasangnya di sini.
async fn receive(out: &mut Out, rx: &mut RecvStream, clip: Clip, side: &Side) -> Result<()> {
    let r = async {
        let len = clip.bytes as usize;
        ensure!(len <= limit(clip.kind), "salinannya terlalu besar");
        // Tumbuh mengikuti yang benar-benar tiba, bukan yang dijanjikan.
        let (mut data, mut told, mut reported) = (vec![], 0, Instant::now());
        while data.len() < len {
            let chunk = match timeout(REPORT, rx.read_chunk((len - data.len()).min(64 * 1024))).await { Ok(c) => Some(c?.context("salinan terpotong")?), Err(_) => None };
            if let Some(c) = &chunk { data.extend_from_slice(c); }
            if told != data.len() && (chunk.is_none() || (data.len() - told) as u64 >= REPORT_BYTES || reported.elapsed() >= REPORT) {
                write_msg(&mut out.tx, &Receipt::Got { bytes: data.len() as u64 }).await?;
                (told, reported) = (data.len(), Instant::now());
            }
        }
        side.put(&Content { kind: clip.kind, data })
    }.await;
    write_msg(&mut out.tx, &match &r { Ok(()) => Receipt::Done, Err(e) => Receipt::Failed { reason: format!("{e:#}") } }).await?;
    out.finish();
    r
}

// ---------------------------------------------------------------- sisi host

/// Viewer menyalin sesuatu.
#[cfg(not(target_os = "android"))]
pub(crate) async fn take(out: &mut Out, rx: &mut RecvStream, clip: Clip, side: &Side, allowed: impl Fn() -> bool) -> Result<()> {
    // Izin yang dicabut di tengah jalan menghentikan kirimannya juga.
    let revoked = async { while allowed() { sleep(TICK).await; } };
    if allowed() { tokio::select! { r = receive(out, rx, clip, side) => return r, _ = revoked => {} } }
    write_msg(&mut out.tx, &Receipt::Failed { reason: "PC tujuan tidak berbagi clipboard".into() }).await?;
    out.finish();
    Ok(())
}

/// Viewer menunggu sesuatu disalin di sini.
#[cfg(not(target_os = "android"))]
pub(crate) async fn answer(line: &Line, out: &mut Out, rx: RecvStream, fresh: bool, side: &Side, allowed: impl Fn() -> bool) -> Result<()> {
    if fresh { side.skip(); }
    let c = loop {
        // Yang disalin selagi tidak diizinkan tidak menyusul belakangan.
        if !allowed() { side.skip(); } else if let Some(c) = side.news() { break c; }
        tokio::select! { _ = sleep(TICK) => {}, _ = out.tx.stopped() => return Ok(()) }
    };
    write_msg(&mut out.tx, &c.head()).await?;
    send(line, out, rx, &c.data, || side.changed() || !allowed()).await
}

// ---------------------------------------------------------------- sisi viewer

/// Berbagi clipboard selama sesinya ada, lintas sambungan ulang. `front`: jendela
/// sesinya sedang dipakai.
pub async fn run(mut link: watch::Receiver<Option<Line>>, front: watch::Receiver<bool>, board: Arc<dyn Board>) {
    let (side, mut on) = (Side::new(board), ON.subscribe());
    loop {
        let Ok(Some(line)) = link.wait_for(|l| l.as_ref().is_some_and(|l| l.clip && l.conn.close_reason().is_none())).await.map(|l| l.clone()) else { return };
        if on.wait_for(|o| *o).await.is_err() { return; }
        let id = line.conn.stable_id();
        let r = tokio::select! {
            r = async { tokio::try_join!(fetch(&line, &side, front.clone()), offer(&line, &side, front.clone())) } => r.map(drop),
            _ = link.wait_for(|l| !l.as_ref().is_some_and(|l| l.clip && l.conn.stable_id() == id)) => Ok(()),
            _ = on.wait_for(|o| !*o) => Ok(()),
        };
        if let Err(e) = r { tracing::debug!("clipboard: {e:#}"); sleep(TICK).await; }
    }
}

/// Mengambil yang disalin di host. Galat hanya bila sambungannya mati.
async fn fetch(line: &Line, side: &Side, mut front: watch::Receiver<bool>) -> Result<()> {
    loop {
        front.wait_for(|f| *f).await?;
        let mut fresh = true;
        loop {
            let (tx, mut rx) = line.conn.open_bi().await?;
            let mut out = Out::new(tx);
            write_msg(&mut out.tx, &Errand::Watch { fresh }).await?;
            let clip = tokio::select! { c = read_msg::<Clip>(&mut rx) => c, _ = left(&mut front) => break };
            let r = match clip { Ok(c) => receive(&mut out, &mut rx, c, side).await, Err(e) => Err(e) };
            if let Err(e) = r {
                if line.conn.close_reason().is_some() { return Err(e); }
                tracing::debug!("salinan dari host tidak jadi: {e:#}");
                sleep(TICK).await;
            }
            fresh = false;
        }
    }
}

/// Selesai setelah jendela sesinya ditinggalkan cukup lama.
async fn left(front: &mut watch::Receiver<bool>) {
    while front.wait_for(|f| !*f).await.is_ok() {
        if !timeout(GRACE, front.wait_for(|f| *f)).await.is_ok_and(|r| r.is_ok()) { return; }
    }
}

/// Mengirim yang disalin di sini. Galat hanya bila sambungannya mati.
async fn offer(line: &Line, side: &Side, mut front: watch::Receiver<bool>) -> Result<()> {
    loop {
        front.wait_for(|f| *f).await?;
        if let Some(c) = side.news() {
            let mut trip = Trip { side, over: false };
            let r = give_unless(line, &c, || side.changed()).await;
            if line.conn.close_reason().is_some() { return r; }
            // Ditolak, atau digantikan yang lebih baru: mengulangnya tidak ada gunanya.
            trip.over = true;
            if let Err(e) = r { tracing::info!("salinan tidak sampai: {e:#}"); }
        }
        let _ = timeout(TICK, front.changed()).await;
    }
}

/// Mengirim satu salinan. Selesai setelah bisa ditempel di host.
pub async fn give(line: &Line, c: &Content) -> Result<()> { give_unless(line, c, || false).await }

async fn give_unless(line: &Line, c: &Content, stale: impl Fn() -> bool) -> Result<()> {
    ensure!(c.data.len() <= limit(c.kind), "salinannya terlalu besar");
    let (tx, rx) = line.conn.open_bi().await?;
    let mut out = Out::new(tx);
    write_msg(&mut out.tx, &Errand::Copied(c.head())).await?;
    send(line, &mut out, rx, &c.data, stale).await
}
