//! Transfer file lewat sambungan sesi yang sudah ada, jadi ikut jalur P2P,
//! enkripsi, dan izinnya. Lajunya memakai sisa jaringan saja (`Spare`), supaya
//! layar dan mouse tetap lancar. Kiriman yang terputus dilanjutkan dari byte
//! terakhir begitu sesinya tersambung lagi.
use crate::words::capital;
use anyhow::{Context, Result, bail, ensure};
use rf_media::bar::{Act, Lane, Moving, Tone, Wish};
use rf_net::{AbortOnDrop, Budget, Connection, RecvStream, SendStream, path, read_msg, write_msg};
use rf_proto::files::{Errand, Parcel, Receipt, hidden, safe_name};
use rf_proto::rate::Spare;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tokio::sync::{Notify, mpsc::{UnboundedReceiver, unbounded_channel}, watch};
use tokio::task::block_in_place;
use tokio::time::{sleep, timeout};

const CHUNK: usize = 64 * 1024;
/// Penerima melapor sesering ini, atau tiap sekian byte.
pub(crate) const REPORT: Duration = Duration::from_millis(50);
pub(crate) const REPORT_BYTES: u64 = 256 * 1024;
/// Jeda antar kabar ke tampilan.
const TELL: Duration = Duration::from_millis(250);
/// Hasil atau galat tetap terlihat selama ini.
const LINGER: Duration = Duration::from_secs(20);
/// Saat video terus memenuhi jaringan, file tetap maju satu potongan tiap sekian lama.
const TRICKLE: Duration = Duration::from_millis(200);
/// Kode aliran yang ditinggalkan sebelum selesai.
const CANCELLED: u32 = 1;
const SUFFIX: &str = ".faldesk";

/// Sambungan yang sedang hidup, dan jatah jaringannya. `clip`: host sedang berbagi
/// clipboard; `gifts`: orang di host bisa menawarkan file; `rush`: file didahulukan
/// daripada layar, dan boleh berubah di tengah kiriman.
#[derive(Clone)]
pub struct Line { pub conn: Connection, pub budget: Arc<Budget>, pub clip: bool, pub gifts: bool, pub rush: Arc<AtomicBool> }

/// Nama yang sedang berjalan, byte yang sudah tersimpan di penerima, dan jumlah seluruhnya.
pub(crate) type Tell<'a> = &'a (dyn Fn(&str, u64, u64) + Send + Sync);

/// Aliran yang ditinggalkan di tengah jalan harus terlihat batal, bukan selesai.
pub(crate) struct Out { pub tx: SendStream, finished: bool }

impl Out {
    pub fn new(tx: SendStream) -> Self { Self { tx, finished: false } }
    pub fn finish(&mut self) { self.finished = true; let _ = self.tx.finish(); }
}

impl Drop for Out { fn drop(&mut self) { if !self.finished { let _ = self.tx.reset(CANCELLED.into()); } } }

// ---------------------------------------------------------------- mengirim

/// Yang akan dikirim. Daftarnya disusun sekali, supaya nomornya tetap sama saat
/// dilanjutkan.
pub struct Load { bases: Vec<Base>, items: Vec<Item>, bytes: u64, pub skipped: AtomicU32, /** File yang sedang dikirim: nomor, ukuran, dan waktu ubahnya. */ now: Mutex<(u32, u64, u64)> }

/// Folder tempat pilihannya berada, atau pilihannya sendiri yang sudah terbuka.
enum Base { Folder(PathBuf), Open(Arc<File>) }

/// `path` dihitung dari `bases[base]`.
struct Item { base: u32, path: PathBuf, folder: bool }

impl Load {
    pub fn of(chosen: &[PathBuf]) -> Result<Self> {
        let (mut l, mut unread) = (Self::empty(), 0);
        for c in chosen {
            let (Some(base), Some(name)) = (c.parent(), c.file_name()) else { bail!("satu drive penuh tidak bisa dikirim, pilih foldernya saja") };
            let meta = fs::metadata(c).map_err(|e| reason(&e, c))?;
            l.bases.push(Base::Folder(base.into()));
            l.add(name.into(), meta.is_dir(), meta.len());
            let mut todo = if meta.is_dir() { vec![PathBuf::from(name)] } else { vec![] };
            while let Some(dir) = todo.pop() {
                let Ok(list) = fs::read_dir(base.join(&dir)) else { unread += 1; continue };
                for e in list.flatten() {
                    // Tautan tidak diikuti: bisa berputar tanpa akhir atau menunjuk ke luar pilihan.
                    let Ok(kind) = e.file_type() else { unread += 1; continue };
                    if kind.is_symlink() { unread += 1; continue; }
                    let path = dir.join(e.file_name());
                    if kind.is_dir() { todo.push(path.clone()); }
                    l.add(path, kind.is_dir(), if kind.is_dir() { 0 } else { e.metadata().map_or(0, |m| m.len()) });
                }
            }
        }
        ensure!(!l.items.is_empty(), "tidak ada yang dipilih");
        l.skipped = unread.into();
        Ok(l)
    }

    fn empty() -> Self { Self { bases: vec![], items: vec![], bytes: 0, skipped: AtomicU32::new(0), now: Mutex::default() } }

    /// Nama dari aplikasi lain bisa berisi garis miring, jadi dibersihkan dulu.
    pub fn given(files: &[(String, Arc<File>)]) -> Result<Self> {
        ensure!(!files.is_empty(), "tidak ada yang dipilih");
        let mut l = Self::empty();
        for (name, f) in files {
            let size = f.metadata().map_err(|e| reason(&e, Path::new(name)))?.len();
            l.bases.push(Base::Open(f.clone()));
            l.add(safe_name(name).into(), false, size);
        }
        Ok(l)
    }

    fn open(&self, i: &Item) -> io::Result<(File, u64, u64)> {
        let f = match &self.bases[i.base as usize] { Base::Folder(d) => File::open(d.join(&i.path))?, Base::Open(f) => f.try_clone()? };
        let m = f.metadata()?;
        let modified = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        Ok((f, m.len(), modified))
    }

    fn add(&mut self, path: PathBuf, folder: bool, size: u64) {
        if !folder { self.bytes += size; }
        self.items.push(Item { base: self.bases.len() as u32 - 1, path, folder });
    }

    /// "laporan.pdf", atau "laporan.pdf dan 3 lainnya".
    pub fn label(&self) -> String {
        let mut tops = self.items.iter().filter(|i| i.path.components().count() == 1);
        let first = tops.next().map(|i| i.path.to_string_lossy().into_owned()).unwrap_or_default();
        and_more(first, tops.count())
    }
}

fn and_more(first: String, more: usize) -> String { if more == 0 { first } else { format!("{first} dan {more} lainnya") } }

/// Yang sudah didengar dari penerima.
#[derive(Default)]
pub(crate) struct Heard { from: Option<(u32, u64, u64)>, got: u64, pub end: Option<Result<(), String>> }

/// Mendengarkan jawaban penerima selama yang kedua masih dipegang.
pub(crate) fn hear(mut rx: RecvStream) -> (watch::Receiver<Heard>, AbortOnDrop) {
    let (hear, heard) = watch::channel(Heard::default());
    (heard, AbortOnDrop(tokio::spawn(async move {
        while let Ok(m) = read_msg(&mut rx).await {
            hear.send_modify(|h| match m {
                Receipt::From { item, at, bytes } => h.from = Some((item, at, bytes)),
                Receipt::Got { bytes } => h.got = bytes,
                Receipt::Done => h.end = Some(Ok(())),
                Receipt::Failed { reason } => h.end = Some(Err(reason)),
            });
        }
    })))
}

/// Menahan pengiriman supaya hanya sisa jaringan yang terpakai.
pub(crate) struct Pace<'a> { line: &'a Line, spare: Spare, at: Option<rf_net::Path>, credit: f64, last: Instant, sent: u64, /** Potongan terakhir dikirim. */ moved: Instant, heard: watch::Receiver<Heard>, measured: (Instant, u64), told: Instant, before: u64, total: u64, tell: Tell<'a> }

impl<'a> Pace<'a> {
    pub fn new(line: &'a Line, heard: watch::Receiver<Heard>, before: u64, total: u64, tell: Tell<'a>) -> Self {
        let (now, at) = (Instant::now(), path(&line.conn));
        Self { line, spare: Spare::new(at.as_ref().map_or(Duration::from_millis(50), |p| p.rtt)), at, credit: 0.0, last: now, sent: 0, moved: now, heard, measured: (now, 0), told: now - TELL, before, total, tell }
    }

    fn got(&self) -> u64 { self.heard.borrow().got }
    fn rtt(&self) -> Duration { self.at.as_ref().map_or(Duration::from_millis(50), |p| p.rtt) }

    fn measure(&mut self, now: Instant, name: &str) {
        self.spare.rush = self.line.rush.load(Relaxed);
        if now - self.measured.0 >= Duration::from_millis(100) {
            let (old, got) = (std::mem::replace(&mut self.at, path(&self.line.conn)), self.got());
            if old.map(|p| p.remote) != self.at.as_ref().map(|p| p.remote.clone()) { self.spare.path_changed(); }
            let speed = (got - self.measured.1) as f64 / (now - self.measured.0).as_secs_f64();
            self.spare.update(self.rtt(), speed, now);
            tracing::debug!("file {:.0} KB/dtk, tiba {:.0} KB/dtk, rtt {:?}{}", self.spare.rate() / 1e3, speed / 1e3, self.rtt(), if self.spare.rush { ", didahulukan" } else { "" });
            self.line.budget.files.store(self.spare.room(self.rtt()) as u32, Relaxed);
            self.measured = (now, got);
        }
        if now - self.told >= TELL { self.told = now; (self.tell)(name, self.before + self.got(), self.total); }
    }

    /// Potongan kecil di jaringan lambat, supaya tidak menjadi antrean.
    pub fn portion(&self, left: u64) -> usize { ((self.spare.rate() * 0.01) as usize).clamp(4096, CHUNK).min(left.min(CHUNK as u64) as usize) }

    /// Menunggu sampai `n` byte boleh dikirim.
    pub async fn wait(&mut self, n: usize, name: &str) -> Result<()> {
        loop {
            if self.heard.borrow().end.is_some() { bail!("penerima berhenti") }
            let now = Instant::now();
            self.measure(now, name);
            let rate = self.spare.rate();
            // Timer bisa terlambat beberapa milidetik; selebihnya tidak ditabung.
            self.credit = (self.credit + rate * (now - self.last).as_secs_f64()).min(rate * 0.02);
            self.last = now;
            let full = self.sent - self.got() >= self.spare.room(self.rtt()) as u64;
            let video = !self.spare.rush && self.line.budget.backlog.load(Relaxed) > 0 && now - self.moved < TRICKLE;
            if self.credit >= 0.0 && !full && !video { self.moved = now; break; }
            let nap = Duration::from_secs_f64((-self.credit / rate).clamp(0.001, 0.05));
            tokio::select! { _ = sleep(nap) => {}, r = self.heard.changed(), if full => r.context("terputus")? }
        }
        self.credit -= n as f64;
        self.sent += n as u64;
        Ok(())
    }
}

impl Drop for Pace<'_> { fn drop(&mut self) { self.line.budget.files.store(0, Relaxed); } }

/// Mengirim seluruh `load`, atau sisanya bila penerima sudah punya sebagian.
async fn push(line: &Line, out: &mut Out, rx: RecvStream, load: &Load, tell: Tell<'_>) -> Result<()> {
    out.tx.set_priority(-10)?;
    let (mut heard, _reader) = hear(rx);
    let r = send_all(line, out, load, heard.clone(), tell).await;
    // Penerima yang menyerah menutup alirannya sambil mengirim alasannya.
    let why = timeout(Duration::from_secs(1), heard.wait_for(|h| h.end.is_some())).await;
    if let Ok(Ok(h)) = why && let Some(Err(reason)) = &h.end { return Err(Said(reason.clone()).into()); }
    r
}

/// Alasan yang dikirim penerima, dibedakan dari aliran yang putus begitu saja. Kosong berarti ditolak.
#[derive(Debug)]
struct Said(String);
impl std::fmt::Display for Said { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str(&self.0) } }
impl std::error::Error for Said {}

async fn send_all(line: &Line, out: &mut Out, load: &Load, mut heard: watch::Receiver<Heard>, tell: Tell<'_>) -> Result<()> {
    write_msg(&mut out.tx, &Parcel::Start { bytes: load.bytes }).await?;
    let (first, resume, before) = heard.wait_for(|h| h.from.is_some() || h.end.is_some()).await?.from.context("penerima menolak")?;
    let mut pace = Pace::new(line, heard.clone(), before, load.bytes, tell);
    let mut buf = vec![0u8; CHUNK];
    let mut name = String::new();
    for (n, i) in load.items.iter().enumerate().skip(first as usize) {
        let path: Vec<String> = i.path.iter().map(|c| c.to_string_lossy().into_owned()).collect();
        name.clone_from(path.last().context("nama kosong")?);
        pace.wait(64, &name).await?;
        if i.folder { write_msg(&mut out.tx, &Parcel::Folder { path }).await?; continue; }
        let Ok((mut file, size, modified)) = block_in_place(|| load.open(i)) else {
            load.skipped.fetch_add(1, Relaxed);
            write_msg(&mut out.tx, &Parcel::Skipped).await?;
            continue;
        };
        // Isi yang berubah sejak terputus tidak boleh disambung dengan yang lama.
        let same = std::mem::replace(&mut *load.now.lock().unwrap(), (n as u32, size, modified)) == (n as u32, size, modified);
        let at = if n as u32 == first && same { resume.min(size) } else { 0 };
        block_in_place(|| file.seek(SeekFrom::Start(at)))?;
        write_msg(&mut out.tx, &Parcel::File { path, size, modified, at }).await?;
        let mut left = size - at;
        while left > 0 {
            let want = pace.portion(left);
            pace.wait(want, &name).await?;
            let got = block_in_place(|| file.read(&mut buf[..want])).map_err(|e| reason(&e, &i.path))?;
            ensure!(got > 0, "file {name} berubah selagi dikirim, coba lagi");
            out.tx.write_all(&buf[..got]).await?;
            left -= got as u64;
        }
    }
    write_msg(&mut out.tx, &Parcel::End).await?;
    out.finish();
    loop {
        if heard.borrow_and_update().end.is_some() { return Ok(()); }
        pace.measure(Instant::now(), &name);
        if let Ok(r) = timeout(TELL, heard.changed()).await { r.context("terputus")?; }
    }
}

// ---------------------------------------------------------------- menerima

/// Kiriman yang sedang diterima. Tetap utuh saat jaringannya putus; melepasnya
/// menghapus file yang belum lengkap.
pub struct Inbox { dir: PathBuf, /** Tandai sebagai unduhan, supaya sistem memeriksanya sebelum dibuka. */ mark: bool, total: u64, item: u32, bytes: u64, /** Folder pilihan yang sedang diisi: nama aslinya, dan letaknya di sini. */ root: Option<(String, PathBuf)>, part: Option<Part>, tops: u32, pub first: Option<PathBuf>, pub skipped: u32 }

struct Part { file: Option<File>, temp: PathBuf, path: Vec<String>, size: u64, modified: u64, at: u64 }
impl Drop for Part { fn drop(&mut self) { if self.file.take().is_some() { let _ = fs::remove_file(&self.temp); } } }

/// Mencoba `nama.pdf`, lalu `nama (2).pdf`, dan seterusnya.
fn unique<T>(dir: &Path, name: &str, make: impl Fn(&Path) -> io::Result<T>) -> io::Result<(PathBuf, T)> {
    let (stem, ext) = name.rfind('.').filter(|i| *i > 0).map_or((name, ""), |i| name.split_at(i));
    for n in 1..10_000 {
        let p = dir.join(if n == 1 { name.to_string() } else { format!("{stem} ({n}){ext}") });
        match make(&p) { Ok(t) => return Ok((p, t)), Err(e) if e.kind() == ErrorKind::AlreadyExists => {} Err(e) => return Err(e) }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// Galat sistem dalam kalimat yang bisa ditindaklanjuti.
fn reason(e: &io::Error, p: &Path) -> anyhow::Error {
    let name = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().trim_end_matches(SUFFIX).to_string();
    match e.kind() {
        ErrorKind::StorageFull => anyhow::anyhow!("ruang penyimpanan tidak cukup untuk {name}"),
        ErrorKind::PermissionDenied => anyhow::anyhow!("tidak ada izin untuk {name}"),
        ErrorKind::NotFound => anyhow::anyhow!("tidak menemukan {name}"),
        _ => anyhow::anyhow!("file {name} gagal: {e}"),
    }
}

impl Inbox {
    pub fn new(dir: PathBuf, mark: bool) -> Self { Self { dir, mark, total: 0, item: 0, bytes: 0, root: None, part: None, tops: 0, first: None, skipped: 0 } }

    pub fn label(&self) -> String {
        let first = self.first.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        and_more(first, self.tops.saturating_sub(1) as usize)
    }

    /// Folder tempat `path` disimpan. Hanya di dalam folder yang dibuat kiriman ini.
    fn place(&self, path: &[String]) -> Result<PathBuf> {
        let [top, middle @ .., _] = path else { return if path.len() == 1 { Ok(self.dir.clone()) } else { bail!("nama kosong") } };
        let (_, root) = self.root.as_ref().filter(|(n, _)| n == top).context("folder tidak dikenal")?;
        Ok(middle.iter().fold(root.clone(), |d, c| d.join(safe_name(c))))
    }

    fn arrived(&mut self, path: &[String], at: PathBuf) { if path.len() == 1 { self.tops += 1; self.first.get_or_insert(at); } }

    fn folder(&mut self, path: Vec<String>) -> Result<()> {
        let (dir, name) = (self.place(&path)?, safe_name(path.last().context("nama kosong")?));
        let made = if path.len() == 1 { unique(&dir, &name, |p| fs::create_dir(p)).map(|(p, _)| p) } else { fs::create_dir_all(dir.join(&name)).map(|_| dir.join(&name)) };
        let made = made.map_err(|e| reason(&e, Path::new(&name)))?;
        if path.len() == 1 { self.root = Some((path[0].clone(), made.clone())); }
        self.arrived(&path, made);
        self.item += 1;
        Ok(())
    }

    fn begin(&mut self, path: Vec<String>, size: u64, modified: u64, at: u64) -> Result<()> {
        if at > 0 {
            ensure!(self.part.as_ref().is_some_and(|p| p.path == path && (p.size, p.modified, p.at) == (size, modified, at)), "sambungan kiriman tidak cocok");
            return Ok(());
        }
        // Isi yang batal disambung tidak lagi dihitung.
        if let Some(old) = self.part.take() { self.bytes -= old.at; }
        let (dir, name) = (self.place(&path)?, safe_name(path.last().context("nama kosong")?));
        fs::create_dir_all(&dir).map_err(|e| reason(&e, &dir))?;
        let (temp, file) = unique(&dir, &format!("{name}{SUFFIX}"), |p| File::create_new(p)).map_err(|e| reason(&e, Path::new(&name)))?;
        let part = self.part.insert(Part { file: Some(file), temp, path, size, modified, at: 0 });
        // Memesan tempatnya sekarang: disk yang penuh ketahuan sebelum mengirim, bukan di ujung.
        if let Some(f) = &part.file { f.set_len(size).map_err(|e| reason(&e, Path::new(&name)))?; }
        Ok(())
    }

    /// Pengirim tidak bisa membacanya, mungkin sejak kiriman terputus di tengahnya.
    fn skip(&mut self) {
        if let Some(old) = self.part.take() { self.bytes -= old.at; }
        self.item += 1;
        self.skipped += 1;
    }

    fn write(&mut self, data: &[u8]) -> Result<()> {
        let p = self.part.as_mut().context("tidak ada file yang terbuka")?;
        p.file.as_mut().context("file sudah ditutup")?.write_all(data).map_err(|e| reason(&e, &p.temp))?;
        p.at += data.len() as u64;
        self.bytes += data.len() as u64;
        Ok(())
    }

    /// Baru sekarang filenya memakai nama aslinya, jadi yang terlihat selalu lengkap.
    fn complete(&mut self) -> Result<()> {
        let mut p = self.part.take().context("tidak ada file yang terbuka")?;
        let name = safe_name(p.path.last().context("nama kosong")?);
        // Menandai mengubah waktunya, jadi waktu aslinya dipasang sesudahnya.
        if self.mark { mark(&p.temp); }
        if let Some(f) = &p.file { let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(p.modified)); }
        p.file = None;
        let saved = (|| {
            let (to, _) = unique(p.temp.parent().unwrap_or(&self.dir), &name, |p| File::create_new(p).map(drop))?;
            fs::rename(&p.temp, &to).inspect_err(|_| { let _ = fs::remove_file(&to); })?;
            Ok(to)
        })().map_err(|e: io::Error| { let _ = fs::remove_file(&p.temp); reason(&e, Path::new(&name)) })?;
        self.arrived(&p.path, saved);
        self.item += 1;
        Ok(())
    }
}

/// Tanda unduhan yang sama dengan buatan browser.
#[cfg(windows)]
fn mark(p: &Path) { let _ = fs::write(format!("{}:Zone.Identifier", p.display()), "[ZoneTransfer]\r\nZoneId=3\r\n"); }

#[cfg(target_os = "macos")]
fn mark(p: &Path) {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" { fn setxattr(path: *const c_char, name: *const c_char, value: *const c_void, size: usize, position: u32, options: c_int) -> c_int; }
    let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (Ok(path), value) = (CString::new(p.as_os_str().as_bytes()), format!("0081;{now:08x};FalDesk;")) else { return };
    // SAFETY: kedua teks berakhir nol, dan `value` hidup selama pemanggilan.
    if unsafe { setxattr(path.as_ptr(), c"com.apple.quarantine".as_ptr(), value.as_ptr().cast(), value.len(), 0, 0) } != 0 { tracing::debug!("menandai unduhan: {}", io::Error::last_os_error()); }
}

/// Linux tidak punya tanda yang dibaca sistemnya; file yang tiba memang tidak boleh langsung dijalankan.
#[cfg(any(target_os = "android", target_os = "linux"))]
fn mark(_: &Path) {}

/// Menerima sampai selesai. `false` bila di sana tidak ada yang dipilih.
async fn pull(out: &mut Out, rx: &mut RecvStream, inbox: &mut Inbox, tell: Tell<'_>) -> Result<bool> {
    match read_msg(rx).await? {
        Parcel::Start { bytes } => inbox.total = bytes,
        Parcel::Nothing { reason } if reason.is_empty() => return Ok(false),
        Parcel::Nothing { reason } => bail!("{reason}"),
        _ => bail!("urutan kiriman salah"),
    }
    let r = receive_all(out, rx, inbox, tell).await;
    let last = match &r { Ok(()) => Receipt::Done, Err(e) => Receipt::Failed { reason: format!("{e:#}") } };
    if write_msg(&mut out.tx, &last).await.is_ok() { out.finish(); }
    r.map(|_| true)
}

async fn receive_all(out: &mut Out, rx: &mut RecvStream, inbox: &mut Inbox, tell: Tell<'_>) -> Result<()> {
    let at = inbox.part.as_ref().map_or(0, |p| p.at);
    write_msg(&mut out.tx, &Receipt::From { item: inbox.item, at, bytes: inbox.bytes }).await?;
    let (mut got, mut told, mut reported, mut shown) = (0u64, 0u64, Instant::now(), None::<Instant>);
    loop {
        // Sebelum menunggu lama, laporkan yang sudah tiba: pengirim mungkin sedang menunggunya.
        let next = {
            let mut next = pin!(read_msg::<Parcel>(rx));
            match timeout(REPORT, &mut next).await {
                Ok(m) => m?,
                Err(_) => { if told != got { write_msg(&mut out.tx, &Receipt::Got { bytes: got }).await?; (told, reported) = (got, Instant::now()); } next.await? }
            }
        };
        match next {
            Parcel::Folder { path } => block_in_place(|| inbox.folder(path))?,
            Parcel::Skipped => inbox.skip(),
            Parcel::End => return Ok(()),
            Parcel::File { path, size, modified, at } => {
                let name = safe_name(path.last().context("nama kosong")?);
                block_in_place(|| inbox.begin(path, size, modified, at))?;
                let mut left = size.checked_sub(at).context("ukuran salah")?;
                while left > 0 {
                    let chunk = match timeout(REPORT, rx.read_chunk(left.min(CHUNK as u64) as usize)).await { Ok(r) => Some(r?.context("kiriman terpotong")?), Err(_) => None };
                    if let Some(c) = &chunk {
                        block_in_place(|| inbox.write(c))?;
                        (left, got) = (left - c.len() as u64, got + c.len() as u64);
                    }
                    if told != got && (chunk.is_none() || got - told >= REPORT_BYTES || reported.elapsed() >= REPORT) {
                        write_msg(&mut out.tx, &Receipt::Got { bytes: got }).await?;
                        (told, reported) = (got, Instant::now());
                    }
                    if shown.is_none_or(|t| t.elapsed() >= TELL) { shown = Some(Instant::now()); tell(&name, inbox.bytes, inbox.total); }
                }
                block_in_place(|| inbox.complete())?;
            }
            Parcel::Start { .. } | Parcel::Nothing { .. } | Parcel::Offer { .. } => bail!("urutan kiriman salah"),
        }
    }
}

// ---------------------------------------------------------------- kabar

/// Kecepatan, dan perkiraan sisa waktunya bila sudah bisa dikira-kira.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rate { pub speed: f64, pub left: Option<Duration> }

/// Menghitung kecepatan yang tidak melompat-lompat. Sisa waktunya memakai rata-rata
/// yang lebih panjang, supaya angkanya tidak naik turun terus.
struct Meter(Mutex<Gauge>);
struct Gauge { began: Instant, at: Instant, done: Option<u64>, fast: f64, calm: f64 }

impl Meter {
    fn new() -> Self { let now = Instant::now(); Self(Mutex::new(Gauge { began: now, at: now, done: None, fast: 0.0, calm: 0.0 })) }

    fn read(&self, done: u64, total: u64) -> Rate {
        let mut g = self.0.lock().unwrap();
        let (now, dt) = (Instant::now(), g.at.elapsed().as_secs_f64());
        match g.done {
            Some(old) if done >= old => if dt >= 0.2 {
                let speed = (done - old) as f64 / dt;
                let blend = |old: f64, part: f64| if old == 0.0 { speed } else { old + (speed - old) * part };
                (g.fast, g.calm) = (blend(g.fast, 0.3), blend(g.calm, 1.0 - (-dt / 5.0).exp()));
                (g.at, g.done) = (now, Some(done));
            },
            _ => *g = Gauge { began: now, at: now, done: Some(done), fast: 0.0, calm: 0.0 },
        }
        let sure = g.calm > 0.0 && g.began.elapsed() > Duration::from_secs(2);
        Rate { speed: g.fast, left: sure.then(|| Duration::from_secs_f64((total.saturating_sub(done) as f64 / g.calm).min(1e8))) }
    }
}

/// "43% dari 1,2 GB, 12,3 MB/dtk, sisa 3 menit"
fn tale(done: u64, total: u64, r: Rate) -> String {
    let mut t = format!("{}% dari {}", percent(done, total), amount(total as f64));
    if r.speed > 0.0 { t += &format!(", {}/dtk", amount(r.speed)); }
    if let Some(l) = r.left { t += &format!(", {}", remaining(l)); }
    t
}

/// Dibulatkan, karena ini hanya perkiraan.
fn remaining(t: Duration) -> String {
    let s = t.as_secs();
    match s {
        0..5 => "hampir selesai".into(),
        5..56 => format!("sisa {} detik", s.div_ceil(5) * 5),
        56..3570 => format!("sisa {} menit", (s + 30) / 60),
        3570..172_800 => match (s + 150) / 300 * 5 { m if m % 60 == 0 => format!("sisa {} jam", m / 60), m => format!("sisa {} jam {} menit", m / 60, m % 60) },
        _ => "sisa lebih dari 2 hari".into(),
    }
}

/// Nama panjang dipotong tengahnya, supaya awal dan jenis filenya tetap terbaca.
fn short(name: &str) -> String {
    let c: Vec<char> = name.chars().collect();
    if c.len() <= 32 { return name.into(); }
    c[..18].iter().chain(['\u{2026}'].iter()).chain(&c[c.len() - 13..]).collect()
}

// ---------------------------------------------------------------- sisi viewer

/// Yang ditampilkan di bilah sesi, untuk satu jalur.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    Idle,
    /// Pemilih file sedang terbuka di layar PC tujuan.
    Choosing,
    /// Orang di PC tujuan ingin mengirim ini, dan menunggu jawaban.
    Offered { what: String, bytes: u64 },
    Moving { sending: bool, name: String, done: u64, total: u64, rate: Rate, /** Kiriman lain yang mengantre. */ waiting: usize },
    /// Sesinya terputus; dilanjutkan begitu tersambung lagi.
    Paused,
    /// `place`: letaknya di PC ini, bila yang ini penerimanya.
    Done { what: String, skipped: u32, place: Option<PathBuf> },
    Failed(String),
}

impl News {
    /// Kalimat untuk orang yang mengendalikan; `None` bila tidak ada yang perlu ditampilkan.
    pub fn shown(self) -> Option<Moving> {
        let plain = |text: String, tone, acts| Moving { brief: text.clone(), text, tone, part: None, acts };
        Some(match self {
            News::Idle => return None,
            News::Choosing => plain("Pilih di layar PC itu, lalu klik Kirim".into(), Tone::Good, &[Act::Stop]),
            News::Offered { what, bytes } => {
                let brief = format!("{}, {}", short(&what), amount(bytes as f64));
                Moving { text: format!("PC itu mengirim {brief}"), brief, tone: Tone::Good, part: None, acts: &[Act::Accept, Act::Refuse] }
            }
            News::Moving { sending, name, done, total, rate, waiting } => {
                let verb = if sending { "Mengirim" } else { "Mengambil" };
                let more = if waiting > 0 { format!(", {waiting} lagi menunggu") } else { String::new() };
                let left = rate.left.map(|l| format!(", {}", remaining(l))).unwrap_or_default();
                Moving {
                    text: format!("{verb} {}, {}{more}", short(&name), tale(done, total, rate)), brief: format!("{verb} {}%{left}", percent(done, total)),
                    tone: Tone::Good, part: Some(done as f32 / total.max(1) as f32), acts: &[Act::Stop],
                }
            }
            News::Paused => plain("Transfer dilanjutkan setelah tersambung".into(), Tone::Warn, &[Act::Stop]),
            News::Done { what, skipped, place } => {
                let (what, bad) = (short(&what), if skipped > 0 { format!(", {skipped} tidak bisa dibaca") } else { String::new() });
                let (long, brief) = if place.is_some() { ("tersimpan di folder Downloads", "tersimpan") } else { ("terkirim ke folder Downloads", "terkirim") };
                Moving { text: format!("{what} {long}{bad}"), brief: format!("{what} {brief}{bad}"), tone: if skipped > 0 { Tone::Warn } else { Tone::Good }, part: None, acts: &[Act::Show] }
            }
            News::Failed(e) => plain(e, Tone::Warn, &[]),
        })
    }
}

/// Tombol di bilah sesi, untuk kiriman yang sedang berjalan atau ditawarkan.
#[derive(Default)]
pub struct Knobs { stop: [Notify; 2], accept: Notify }

impl Knobs {
    pub fn turn(&self, l: Lane, a: Act) {
        match a { Act::Stop | Act::Refuse => self.stop[l as usize].notify_waiters(), Act::Accept => self.accept.notify_waiters(), Act::Show => {} }
    }
}

/// Tawaran dari orang di PC tujuan, dan aliran tempat menjawabnya.
struct Gift { line: Line, out: Out, rx: RecvStream, id: u64, what: String, bytes: u64 }

impl Gift {
    /// `true` bila diterima. Yang ditarik kembali, atau sambungannya mati, dianggap tidak jadi.
    async fn answered(&mut self, knobs: &Knobs, news: &impl Fn(News)) -> bool {
        // Didengarkan sebelum ditampilkan, supaya jawaban yang cepat tidak terlewat.
        let (yes, no) = (knobs.accept.notified(), knobs.stop[Lane::Get as usize].notified());
        news(News::Offered { what: self.what.clone(), bytes: self.bytes });
        tokio::select! {
            _ = yes => return true,
            _ = no => {}
            _ = self.rx.received_reset() => return false,
        }
        // Alasan kosong berarti memang ditolak, bukan gagal.
        if write_msg(&mut self.out.tx, &Receipt::Failed { reason: String::new() }).await.is_ok() { self.out.finish(); }
        false
    }
}

enum Job { Wish(Wish), Gift(Box<Gift>) }

/// Mengirim dan mengambil bersamaan, masing-masing satu per satu di jalurnya, lintas
/// sambungan ulang. Selesai saat `wishes` ditutup.
pub async fn run(link: watch::Receiver<Option<Line>>, mut wishes: UnboundedReceiver<Wish>, knobs: Arc<Knobs>, dir: PathBuf, news: impl Fn(Lane, News) + Send + Sync) {
    let ((send, sends), (get, gets)) = (unbounded_channel(), unbounded_channel());
    let now = link.clone();
    let split = async move {
        while let Some(w) = wishes.recv().await {
            match w {
                Wish::Send(_) | Wish::Give(_) => { let _ = send.send(w); }
                Wish::Fetch { .. } => { let _ = get.send(w); }
                Wish::Reveal => { let line = now.borrow().clone(); if let Some(l) = line && let Err(e) = show_there(&l).await { tracing::info!("menunjukkan file: {e:#}"); } }
            }
        }
    };
    tokio::join!(split, lane(Lane::Send, link.clone(), sends, &knobs, &dir, &news), lane(Lane::Get, link, gets, &knobs, &dir, &news));
}

async fn show_there(line: &Line) -> Result<()> {
    let mut out = Out::new(line.conn.open_bi().await?.0);
    write_msg(&mut out.tx, &Errand::Reveal).await?;
    out.finish();
    Ok(())
}

async fn lane(l: Lane, mut link: watch::Receiver<Option<Line>>, mut wishes: UnboundedReceiver<Wish>, knobs: &Knobs, dir: &Path, news: &(impl Fn(Lane, News) + Send + Sync)) {
    let news = |n: News| news(l, n);
    let mut showing = false;
    loop {
        let mut job = tokio::select! {
            w = wishes.recv() => match w { Some(w) => Job::Wish(w), None => return },
            g = offered(&mut link), if l == Lane::Get => Job::Gift(Box::new(g)),
            _ = sleep(LINGER), if showing => { news(News::Idle); showing = false; continue }
        };
        if let Job::Gift(g) = &mut job && !g.answered(knobs, &news).await { news(News::Idle); showing = false; continue; }
        let r = tokio::select! {
            r = work(&mut link, &wishes, job, dir, &news) => r,
            _ = knobs.stop[l as usize].notified() => Ok(News::Idle),
        };
        showing = true;
        news(r.unwrap_or_else(|e| { tracing::info!("transfer file: {e:#}"); News::Failed(capital(&format!("{e:#}"))) }));
    }
}

/// Menunggu sampai orang di PC tujuan menawarkan sesuatu.
async fn offered(link: &mut watch::Receiver<Option<Line>>) -> Gift {
    loop {
        let Ok(Some(line)) = link.wait_for(|l| l.as_ref().is_some_and(|l| l.gifts && l.conn.close_reason().is_none())).await.map(|l| l.clone()) else { return std::future::pending().await };
        let r = async {
            let (tx, mut rx) = line.conn.open_bi().await?;
            let mut out = Out::new(tx);
            write_msg(&mut out.tx, &Errand::Wait).await?;
            let Parcel::Offer { id, what, bytes } = read_msg(&mut rx).await? else { bail!("urutan kiriman salah") };
            // Namanya ditampilkan sebelum ada yang disetujui.
            let what = what.chars().filter(|c| !hidden(*c)).take(120).collect();
            anyhow::Ok(Gift { line: line.clone(), out, rx, id, what, bytes })
        }.await;
        match r { Ok(g) => return g, Err(e) => { tracing::debug!("menunggu tawaran: {e:#}"); sleep(Duration::from_millis(500)).await; } }
    }
}

/// Satu kiriman sampai selesai, disambung lagi setiap kali sesinya terputus.
async fn work(link: &mut watch::Receiver<Option<Line>>, waiting: &UnboundedReceiver<Wish>, job: Job, dir: &Path, news: &(impl Fn(News) + Send + Sync)) -> Result<News> {
    let mut id = fresh_id()?;
    let meter = Meter::new();
    let sending = matches!(job, Job::Wish(Wish::Send(_) | Wish::Give(_)));
    let tell = |name: &str, done: u64, total: u64| { let total = total.max(done); news(News::Moving { sending, name: name.into(), done, total, rate: meter.read(done, total), waiting: waiting.len() }) };
    let load = match &job {
        Job::Wish(Wish::Send(chosen)) => { let c = chosen.clone(); Some(tokio::task::spawn_blocking(move || Load::of(&c)).await??) }
        Job::Wish(Wish::Give(files)) => Some(Load::given(files)?),
        _ => None,
    };
    let folder = matches!(job, Job::Wish(Wish::Fetch { folder: true }));
    // Sambungan yang lama ditahan, bukan hanya nomornya: nomor itu alamat memori, dan setelah
    // dilepas bisa dipakai sambungan baru, yang lalu dikira masih yang lama.
    let (mut inbox, mut last) = (Inbox::new(dir.into(), true), None::<Line>);
    // Tawaran yang baru diterima dijawab di alirannya sendiri.
    let (gift, mut open) = match job { Job::Gift(g) => { id = g.id; (true, Some((g.line, g.out, g.rx))) } Job::Wish(_) => (false, None) };
    loop {
        let (line, open) = match open.take() {
            Some((line, out, rx)) => (line, Some((out, rx))),
            None => (link.wait_for(|l| l.as_ref().is_some_and(|l| last.as_ref().is_none_or(|old| old.conn.stable_id() != l.conn.stable_id()))).await.context("sesi berakhir")?.clone().context("sesi berakhir")?, None),
        };
        last = Some(line.clone());
        let r = async {
            let accepted = open.is_some();
            let (mut out, mut rx) = match open { Some(o) => o, None => { let (tx, rx) = line.conn.open_bi().await?; (Out::new(tx), rx) } };
            if let Some(load) = &load {
                write_msg(&mut out.tx, &Errand::Send { id }).await?;
                push(&line, &mut out, rx, load, &tell).await?;
                return Ok(News::Done { what: load.label(), skipped: load.skipped.load(Relaxed), place: None });
            }
            if gift { if !accepted { write_msg(&mut out.tx, &Errand::Take { id }).await?; } } else {
                if inbox.item == 0 && inbox.part.is_none() { news(News::Choosing); }
                write_msg(&mut out.tx, &Errand::Fetch { id, folder }).await?;
            }
            let got = pull(&mut out, &mut rx, &mut inbox, &tell).await;
            // Alirannya diputus dari sana, bukan oleh jaringan.
            if got.is_err() && matches!(timeout(Duration::ZERO, rx.received_reset()).await, Ok(Ok(Some(_)))) { bail!("dibatalkan di PC tujuan"); }
            if !got? { return Ok(News::Idle); }
            Ok(News::Done { what: inbox.label(), skipped: inbox.skipped, place: inbox.first.clone() })
        }.await;
        match r {
            // Yang mati sambungannya, bukan kirimannya.
            Err(e) if line.conn.close_reason().is_some() => { tracing::info!("transfer menunggu sambungan: {e:#}"); news(News::Paused); }
            r => return r,
        }
    }
}

/// Nomor kiriman, yang tetap sama saat dilanjutkan.
fn fresh_id() -> Result<u64> { Ok(u64::from_le_bytes(rf_net::SecretKey::generate().to_bytes()[..8].try_into()?)) }

/// Menampilkan file di pengelola file sistem.
#[cfg(not(target_os = "android"))]
pub fn reveal(p: &Path) {
    #[cfg(windows)]
    let r = { use std::os::windows::process::CommandExt; std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", p.display())).spawn() };
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg("-R").arg(p).spawn();
    // Pengelola filenya beragam, jadi yang dibuka cukup foldernya.
    #[cfg(target_os = "linux")]
    let r = std::process::Command::new("xdg-open").arg(p.parent().unwrap_or(p)).spawn();
    if let Err(e) = r { tracing::warn!("membuka folder: {e}"); }
}

// ---------------------------------------------------------------- sisi host

#[cfg(not(target_os = "android"))]
pub use host::{Move, Office, serve};

#[cfg(not(target_os = "android"))]
mod host {
    use super::*;
    use crate::clip::{self, Board, Side};
    use crate::control::Control;
    use crate::store;
    use rf_net::EndpointId;
    use std::collections::VecDeque;
    use std::sync::OnceLock;
    use tokio::sync::Mutex as Slot;

    /// Satu kiriman, untuk dibaca orang di PC ini. `stop`: ia yang memulainya, jadi ia juga bisa membatalkannya.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Move { pub title: String, pub detail: String, pub part: Option<f32>, pub stop: bool }

    impl Move {
        fn over(title: String) -> Self { Self { title, detail: String::new(), part: None, stop: false } }
        fn running(verb: &str, name: &str, done: u64, total: u64, rate: Rate, stop: bool) -> Self {
            let total = total.max(done);
            Self { title: format!("{verb} {}", short(name)), detail: tale(done, total, rate), part: Some(done as f32 / total.max(1) as f32), stop }
        }
        /// Satu baris pendek.
        pub fn brief(&self) -> String { self.part.map_or_else(|| self.title.clone(), |p| format!("{}, {}%", self.title, (p * 100.0) as u32)) }
    }

    /// Milik tamu yang mana, kabar kedua jalurnya, dan kiriman terakhir yang tiba.
    struct Seen { who: EndpointId, moves: [Option<Move>; 2], last: Option<PathBuf> }

    /// Yang ingin dikirim orang di PC ini, sampai diterima, ditolak, atau dibatalkannya.
    struct Given { id: u64, to: EndpointId, load: Load, gone: Notify, /** Hanya satu aliran yang mengantarnya dalam satu waktu. */ busy: Slot<()> }

    /// Kiriman yang belum selesai bertahan di sini selama sesinya terputus.
    #[derive(Default)]
    pub struct Office {
        inbox: Slot<Option<(EndpointId, u64, Inbox)>>,
        outbox: Slot<Option<(EndpointId, u64, Arc<Load>)>>,
        seen: Mutex<Option<Seen>>,
        gifts: Mutex<VecDeque<Arc<Given>>>,
        added: Notify,
        /// Tamu yang bisa ditawari file; versi lama tidak bisa.
        taker: Mutex<Option<EndpointId>>,
        /// Untuk pengujian: folder tujuan, pengganti pemilih file, dan pengganti clipboard.
        pub dir: OnceLock<PathBuf>,
        pub preset: OnceLock<Vec<PathBuf>>,
        pub board: OnceLock<Arc<dyn Board>>,
    }

    impl Office {
        /// Yang sedang atau terakhir dipindahkan tamu itu, untuk orang di PC ini.
        pub fn moves(&self, who: EndpointId) -> Vec<Move> { self.seen.lock().unwrap().as_ref().filter(|s| s.who == who).map(|s| s.moves.iter().flatten().cloned().collect()).unwrap_or_default() }

        fn say(&self, who: EndpointId, l: Lane, m: Option<Move>) { self.edit(who, |s| s.moves[l as usize] = m); }
        fn edit(&self, who: EndpointId, f: impl FnOnce(&mut Seen)) {
            let mut s = self.seen.lock().unwrap();
            if s.as_ref().is_none_or(|s| s.who != who) { *s = None; }
            f(s.get_or_insert(Seen { who, moves: [None, None], last: None }));
        }

        pub fn can_give(&self, to: EndpointId) -> bool { *self.taker.lock().unwrap() == Some(to) }

        /// Menawarkan file ke tamu. Menyusun daftarnya bisa lama bila foldernya besar.
        pub fn give(&self, to: EndpointId, chosen: &[PathBuf]) {
            let load = match Load::of(chosen) { Ok(l) => l, Err(e) => return self.say(to, Lane::Get, Some(Move::over(capital(&format!("{e:#}"))))) };
            let Ok(id) = fresh_id() else { return };
            self.gifts.lock().unwrap().push_back(Arc::new(Given { id, to, load, gone: Notify::new(), busy: Slot::default() }));
            self.waiting(to);
            self.added.notify_waiters();
        }

        fn first(&self, to: EndpointId) -> Option<Arc<Given>> { self.gifts.lock().unwrap().iter().find(|g| g.to == to).cloned() }
        fn find(&self, to: EndpointId, id: u64) -> Option<Arc<Given>> { self.gifts.lock().unwrap().iter().find(|g| g.to == to && g.id == id).cloned() }
        fn forget(&self, id: u64) { self.gifts.lock().unwrap().retain(|g| g.id != id); }

        /// Kabar tawaran terdepan, bila belum ada yang berjalan di jalur itu.
        fn waiting(&self, to: EndpointId) {
            let Some(g) = self.first(to) else { return };
            self.edit(to, |s| {
                let m = &mut s.moves[Lane::Get as usize];
                if m.as_ref().is_none_or(|m| m.part.is_none()) { *m = Some(Move { title: format!("Ditawarkan: {}", short(&g.load.label())), detail: format!("{}, menunggu diterima", amount(g.load.bytes as f64)), part: None, stop: true }); }
            });
        }

        /// Orang di PC ini membatalkan yang sedang ditawarkan atau dikirimnya.
        pub fn withdraw(&self, to: EndpointId) {
            let Some(g) = self.first(to) else { return };
            self.forget(g.id);
            self.say(to, Lane::Get, None);
            g.gone.notify_waiters();
            self.waiting(to);
        }

        /// Tamunya pergi dan tidak akan melanjutkan.
        pub async fn clear(&self) {
            self.inbox.lock().await.take();
            self.outbox.lock().await.take();
            self.gifts.lock().unwrap().clear();
            (*self.seen.lock().unwrap(), *self.taker.lock().unwrap()) = (None, None);
        }
    }

    /// Melayani transfer selama sesi berjalan.
    pub async fn serve(line: Line, control: Arc<Control>, who: String) {
        let mut jobs = tokio::task::JoinSet::new();
        let side = Arc::new(Side::new(control.files.board.get().cloned().unwrap_or_else(|| Arc::new(clip::System))));
        while let Ok((tx, rx)) = line.conn.accept_bi().await {
            while jobs.try_join_next().is_some() {}
            let (line, control, who, side) = (line.clone(), control.clone(), who.clone(), side.clone());
            jobs.spawn(async move { if let Err(e) = job(&line, &control, &who, &side, Out::new(tx), rx).await { tracing::info!("transfer: {e:#}"); } });
        }
    }

    async fn job(line: &Line, control: &Control, who: &str, side: &Side, mut out: Out, mut rx: RecvStream) -> Result<()> {
        const DENIED: &str = "PC tujuan hanya mengizinkan melihat";
        let errand = timeout(Duration::from_secs(10), read_msg(&mut rx)).await.context("viewer diam")??;
        let (office, key) = (&control.files, line.conn.remote_id());
        let shares = || control.input() && clip::on();
        match errand {
            Errand::Copied(c) => return clip::take(&mut out, &mut rx, c, side, shares).await,
            Errand::Watch { fresh } => return clip::answer(line, &mut out, rx, fresh, side, shares).await,
            // Dimulai orang di PC ini, jadi tidak bergantung pada izin mengendalikan.
            Errand::Wait => return offer(line, &mut out, rx, office).await,
            Errand::Take { id } => return match office.find(key, id) {
                Some(g) => { let _busy = g.busy.lock().await; deliver(line, &mut out, rx, office, &g).await }
                None => { write_msg(&mut out.tx, &Parcel::Nothing { reason: "kiriman itu sudah dibatalkan di sana".into() }).await?; out.finish(); Ok(()) }
            },
            _ => {}
        }
        if !control.input() {
            match errand { Errand::Fetch { .. } => write_msg(&mut out.tx, &Parcel::Nothing { reason: DENIED.into() }).await?, _ => write_msg(&mut out.tx, &Receipt::Failed { reason: DENIED.into() }).await? }
            out.finish();
            return Ok(());
        }
        // Izin yang dicabut di tengah jalan menghentikan kirimannya juga.
        let revoked = async { while control.input() { sleep(Duration::from_millis(200)).await; } };
        let meter = Meter::new();
        match errand {
            Errand::Send { id } => {
                let mut slot = office.inbox.lock().await;
                if !slot.as_ref().is_some_and(|(k, i, _)| *k == key && *i == id) {
                    let dir = match office.dir.get() { Some(d) => d.clone(), None => store::downloads()? };
                    *slot = Some((key, id, Inbox::new(dir, false)));
                }
                let Some((_, _, inbox)) = slot.as_mut() else { return Ok(()) };
                let tell = |name: &str, done: u64, total: u64| office.say(key, Lane::Send, Some(Move::running("Menerima", name, done, total, meter.read(done, total), false)));
                let r = tokio::select! { r = pull(&mut out, &mut rx, inbox, &tell) => r, _ = revoked => {
                    let _ = write_msg(&mut out.tx, &Receipt::Failed { reason: DENIED.into() }).await;
                    out.finish();
                    Err(anyhow::anyhow!(DENIED))
                } };
                match &r {
                    Ok(_) => office.edit(key, |s| (s.moves[Lane::Send as usize], s.last) = (Some(Move::over(format!("Diterima: {}", inbox.label()))), inbox.first.clone())),
                    // Disimpan untuk dilanjutkan.
                    Err(_) if line.conn.close_reason().is_some() => return r.map(drop),
                    Err(_) => office.say(key, Lane::Send, None),
                }
                *slot = None;
                r.map(drop)
            }
            Errand::Fetch { id, folder } => {
                let mut slot = office.outbox.lock().await;
                let known = slot.as_ref().filter(|(k, i, _)| *k == key && *i == id).map(|(_, _, l)| l.clone());
                let load = match known {
                    Some(l) => l,
                    None => {
                        *slot = None;
                        let chosen = match office.preset.get() {
                            Some(p) => p.clone(),
                            // Pemilihnya ikut tertutup bila viewer membatalkan.
                            None => tokio::select! { c = rf_media::pick::choose(folder, &format!("Kirim ke {who}")) => c, _ = out.tx.stopped() => bail!("dibatalkan") },
                        };
                        let made = if chosen.is_empty() { Err(String::new()) } else { tokio::task::spawn_blocking(move || Load::of(&chosen)).await?.map_err(|e| format!("{e:#}")) };
                        let l = match made {
                            Ok(l) => Arc::new(l),
                            Err(reason) => { write_msg(&mut out.tx, &Parcel::Nothing { reason }).await?; out.finish(); return Ok(()); }
                        };
                        *slot = Some((key, id, l.clone()));
                        l
                    }
                };
                let tell = |name: &str, done: u64, total: u64| office.say(key, Lane::Get, Some(Move::running("Mengirim", name, done, total, meter.read(done, total), false)));
                let r = tokio::select! { r = push(line, &mut out, rx, &load, &tell) => r, _ = revoked => Err(anyhow::anyhow!(DENIED)) };
                match &r {
                    Ok(()) => office.say(key, Lane::Get, Some(Move::over(format!("Diambil: {}", load.label())))),
                    Err(_) if line.conn.close_reason().is_some() => return r,
                    Err(_) => office.say(key, Lane::Get, None),
                }
                *slot = None;
                r
            }
            Errand::Reveal => {
                let last = office.seen.lock().unwrap().as_ref().filter(|s| s.who == key).and_then(|s| s.last.clone());
                if let Some(p) = last { reveal(&p); }
                out.finish();
                Ok(())
            }
            Errand::Copied(_) | Errand::Watch { .. } | Errand::Wait | Errand::Take { .. } => unreachable!("sudah dijawab di atas"),
        }
    }

    /// Viewer siap menerima tawaran berikutnya.
    async fn offer(line: &Line, out: &mut Out, rx: RecvStream, office: &Office) -> Result<()> {
        let key = line.conn.remote_id();
        *office.taker.lock().unwrap() = Some(key);
        loop {
            // Didaftarkan sebelum melihat, supaya yang datang di antaranya tidak terlewat.
            let added = office.added.notified();
            let Some(g) = office.first(key) else { tokio::select! { _ = added => continue, _ = out.tx.stopped() => return Ok(()) } };
            // Permintaan ini bisa mendahului penolakan di aliran sebelumnya, yang masih memegangnya.
            let _busy = g.busy.lock().await;
            if office.find(key, g.id).is_none() { continue; }
            office.waiting(key);
            write_msg(&mut out.tx, &Parcel::Offer { id: g.id, what: g.load.label(), bytes: g.load.bytes }).await?;
            return deliver(line, out, rx, office, &g).await;
        }
    }

    async fn deliver(line: &Line, out: &mut Out, rx: RecvStream, office: &Office, g: &Given) -> Result<()> {
        let (taken, meter) = (AtomicBool::new(false), Meter::new());
        let tell = |name: &str, done: u64, total: u64| { taken.store(true, Relaxed); office.say(g.to, Lane::Get, Some(Move::running("Mengirim", name, done, total, meter.read(done, total), true))); };
        let r = tokio::select! {
            r = push(line, out, rx, &g.load, &tell) => r,
            // Sudah dicatat di `withdraw`; melepas alirannya mengabari viewer.
            _ = g.gone.notified() => return Ok(()),
        };
        let name = short(&g.load.label());
        let end = match &r {
            Ok(()) => format!("Terkirim: {name}"),
            // Bertahan untuk dilanjutkan, atau ditawarkan lagi.
            Err(_) if line.conn.close_reason().is_some() => return r,
            Err(e) => match (e.downcast_ref::<Said>(), taken.load(Relaxed)) {
                (Some(s), _) if s.0.is_empty() => format!("Ditolak: {name}"),
                (Some(s), _) => format!("Tidak sampai: {}", s.0),
                (None, true) => format!("Dibatalkan di sana: {name}"),
                // Belum sempat dijawab, misalnya karena viewer sedang mengambil file lain.
                (None, false) => return r,
            },
        };
        office.forget(g.id);
        office.say(g.to, Lane::Get, Some(Move::over(end)));
        office.waiting(g.to);
        Ok(())
    }
}

/// 100 hanya bila benar-benar selesai.
pub fn percent(done: u64, total: u64) -> u64 { if total == 0 { 100 } else { (done as u128 * 100 / total as u128).min(100) as u64 } }

/// "12,3 MB"
pub fn amount(bytes: f64) -> String {
    let (v, unit) = if bytes >= 1e9 { (bytes / 1e9, "GB") } else if bytes >= 1e6 { (bytes / 1e6, "MB") } else { (bytes / 1e3, "KB") };
    if v >= 100.0 || unit == "KB" { format!("{v:.0} {unit}") } else { format!("{v:.1} {unit}").replace('.', ",") }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn folder() -> PathBuf {
        let d = std::env::temp_dir().join(format!("rf-file-{}", rf_net::SecretKey::generate().public().fmt_short()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn nothing_is_overwritten_and_nothing_unfinished_is_left() {
        let d = folder();
        fs::write(d.join("a.txt"), "lama").unwrap();
        let mut i = Inbox::new(d.clone(), true);
        i.begin(vec!["a.txt".into()], 4, 1_700_000_000, 0).unwrap();
        assert!(!d.join("a (2).txt").exists(), "file yang belum lengkap memakai nama aslinya");
        i.write(b"baru").unwrap();
        i.complete().unwrap();
        assert_eq!((fs::read(d.join("a.txt")).unwrap(), fs::read(d.join("a (2).txt")).unwrap()), (b"lama".to_vec(), b"baru".to_vec()));
        assert_eq!(fs::metadata(d.join("a (2).txt")).unwrap().modified().unwrap(), UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        #[cfg(windows)]
        assert!(fs::read_to_string(format!("{}:Zone.Identifier", d.join("a (2).txt").display())).unwrap().contains("ZoneId=3"));
        i.begin(vec!["b.txt".into()], 100, 0, 0).unwrap();
        i.write(b"separuh").unwrap();
        drop(i);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2, "sisa file yang batal tertinggal");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_folder_cannot_reach_outside_itself() {
        let d = folder();
        let inside = d.join("unduhan");
        fs::create_dir_all(inside.join("kerja")).unwrap();
        let mut i = Inbox::new(inside.clone(), false);
        let p = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(i.begin(p(&["kerja", "x.txt"]), 0, 0, 0).is_err(), "folder milik pengguna ikut diisi");
        assert!(i.begin(vec![], 0, 0, 0).is_err() && i.folder(vec![]).is_err());
        i.folder(p(&["kerja"])).unwrap();
        i.folder(p(&["kerja", ".."])).unwrap();
        i.begin(p(&["kerja", "..", "..", "x.txt"]), 1, 0, 0).unwrap();
        i.write(b"x").unwrap();
        i.complete().unwrap();
        assert!(inside.join("kerja (2)/_/_/x.txt").exists());
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1, "ada yang keluar dari folder unduhan");
        assert_eq!(fs::read_dir(inside.join("kerja")).unwrap().count(), 0);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn numbers_read_naturally() {
        assert_eq!([amount(0.0), amount(1_540.0), amount(12_340_000.0), amount(999e6), amount(2.5e9)], ["0 KB", "2 KB", "12,3 MB", "999 MB", "2,5 GB"]);
        assert_eq!([percent(0, 0), percent(999, 1000), percent(5, 5), percent(9, 5)], [100, 99, 100, 100]);
        let left = |s| remaining(Duration::from_secs(s));
        assert_eq!([left(0), left(4), left(5), left(41), left(55), left(56), left(89), left(150)], ["hampir selesai", "hampir selesai", "sisa 5 detik", "sisa 45 detik", "sisa 55 detik", "sisa 1 menit", "sisa 1 menit", "sisa 3 menit"]);
        assert_eq!([left(3569), left(3570), left(3600), left(7500), left(172_799), left(u64::MAX / 2)], ["sisa 59 menit", "sisa 1 jam", "sisa 1 jam", "sisa 2 jam 5 menit", "sisa 48 jam", "sisa lebih dari 2 hari"]);
        assert_eq!(tale(430, 1000, Rate::default()), "43% dari 1 KB");
        assert_eq!(tale(516_000_000, 1_200_000_000, Rate { speed: 12_300_000.0, left: Some(Duration::from_secs(170)) }), "43% dari 1,2 GB, 12,3 MB/dtk, sisa 3 menit");
        assert_eq!(short("laporan.pdf"), "laporan.pdf");
        assert_eq!(short("laporan-keuangan-tahunan-cabang-surabaya-final.pdf"), "laporan-keuangan-t\u{2026}aya-final.pdf");
    }

    #[test]
    fn speed_and_time_left_settle_down() {
        let m = Meter::new();
        assert_eq!(m.read(0, 1_000_000), Rate::default());
        let mut r = Rate::default();
        for n in 1..=9 { std::thread::sleep(Duration::from_millis(250)); r = m.read(n * 25_000, 1_000_000); }
        // Timer Windows bisa terlambat, jadi batasnya longgar.
        assert!((60_000.0..105_000.0).contains(&r.speed), "{r:?}");
        assert!(r.left.is_some_and(|l| (6..=13).contains(&l.as_secs())), "{r:?}");
        // Mulai dari awal lagi, misalnya karena filenya berubah: angkanya tidak boleh ngawur.
        assert_eq!(m.read(10, 1_000_000), Rate::default());
    }
}
