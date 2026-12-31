//! Transfer file lewat sambungan sesi yang sudah ada, jadi ikut jalur P2P,
//! enkripsi, dan izinnya. Lajunya memakai sisa jaringan saja (`Spare`), supaya
//! layar dan mouse tetap lancar. Kiriman yang terputus dilanjutkan dari byte
//! terakhir begitu sesinya tersambung lagi.
use crate::words::capital;
use anyhow::{Context, Result, bail, ensure};
use rf_media::bar::{Act, Moving, Tone, Wish};
use rf_net::{AbortOnDrop, Budget, Connection, RecvStream, SendStream, path, read_msg, write_msg};
use rf_proto::files::{Errand, Parcel, Receipt, safe_name};
use rf_proto::rate::Spare;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tokio::sync::{Notify, mpsc::UnboundedReceiver, watch};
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

/// Sambungan yang sedang hidup, dan jatah jaringannya. `clip`: host sedang berbagi clipboard.
#[derive(Clone)]
pub struct Line { pub conn: Connection, pub budget: Arc<Budget>, pub clip: bool }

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
        if now - self.measured.0 >= Duration::from_millis(100) {
            let (old, got) = (std::mem::replace(&mut self.at, path(&self.line.conn)), self.got());
            if old.map(|p| p.remote) != self.at.as_ref().map(|p| p.remote.clone()) { self.spare.path_changed(); }
            let speed = (got - self.measured.1) as f64 / (now - self.measured.0).as_secs_f64();
            self.spare.update(self.rtt(), speed, now);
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
            let video = self.line.budget.backlog.load(Relaxed) > 0 && now - self.moved < TRICKLE;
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
    if let Ok(Ok(h)) = why && let Some(Err(reason)) = &h.end { bail!("{reason}") }
    r
}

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

#[cfg(target_os = "android")]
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
            Parcel::Start { .. } | Parcel::Nothing { .. } => bail!("urutan kiriman salah"),
        }
    }
}

// ---------------------------------------------------------------- sisi viewer

/// Yang ditampilkan di bilah sesi.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    Idle,
    /// Pemilih file sedang terbuka di layar PC tujuan.
    Choosing,
    Moving { sending: bool, name: String, done: u64, total: u64, /** Byte per detik. */ speed: f64, /** Kiriman lain yang mengantre. */ waiting: usize },
    /// Sesinya terputus; dilanjutkan begitu tersambung lagi.
    Paused,
    /// `place`: letaknya di PC ini, bila yang ini penerimanya.
    Done { what: String, skipped: u32, place: Option<PathBuf> },
    Failed(String),
}

impl News {
    /// Kalimat untuk orang yang mengendalikan; `None` bila tidak ada yang perlu ditampilkan.
    pub fn shown(self) -> Option<Moving> {
        let (text, tone, part, act) = match self {
            News::Idle => return None,
            News::Choosing => ("Pilih di layar PC itu, lalu klik Kirim".into(), Tone::Good, None, Some(Act::Stop)),
            News::Moving { sending, name, done, total, speed, waiting } => {
                let mut t = format!("{} {name}, {}%", if sending { "Mengirim" } else { "Mengambil" }, percent(done, total));
                if speed > 0.0 { t += &format!(", {}/dtk", amount(speed)); }
                if waiting > 0 { t += &format!(", {waiting} lagi menunggu"); }
                (t, Tone::Good, Some(done as f32 / total.max(1) as f32), Some(Act::Stop))
            }
            News::Paused => ("Transfer dilanjutkan setelah tersambung".into(), Tone::Warn, None, Some(Act::Stop)),
            News::Done { what, skipped, place } => {
                let mut t = format!("{what} {}", if place.is_some() { "tersimpan di folder Downloads" } else { "terkirim ke folder Downloads" });
                if skipped > 0 { t += &format!(", {skipped} tidak bisa dibaca"); }
                (t, if skipped > 0 { Tone::Warn } else { Tone::Good }, None, Some(Act::Show))
            }
            News::Failed(e) => (e, Tone::Warn, None, None),
        };
        Some(Moving { text, tone, part, act })
    }
}

/// Menghitung kecepatan yang tidak melompat-lompat.
struct Meter(Mutex<(Instant, u64, f64)>);

impl Meter {
    fn new() -> Self { Self(Mutex::new((Instant::now(), u64::MAX, 0.0))) }
    fn read(&self, done: u64) -> f64 {
        let mut m = self.0.lock().unwrap();
        let (dt, moved) = (m.0.elapsed().as_secs_f64(), done.saturating_sub(m.1));
        if m.1 == u64::MAX || done < m.1 { *m = (Instant::now(), done, 0.0); }
        else if dt >= 0.2 { let now = moved as f64 / dt; *m = (Instant::now(), done, if m.2 == 0.0 { now } else { m.2 * 0.7 + now * 0.3 }); }
        m.2
    }
}

/// Mengerjakan permintaan satu per satu, lintas sambungan ulang. Selesai saat
/// `wishes` atau `link` ditutup.
pub async fn run(mut link: watch::Receiver<Option<Line>>, mut wishes: UnboundedReceiver<Wish>, stop: Arc<Notify>, dir: PathBuf, news: impl Fn(News) + Send + Sync) {
    let mut showing = false;
    loop {
        let next = if showing { timeout(LINGER, wishes.recv()).await } else { Ok(wishes.recv().await) };
        let wish = match next { Ok(Some(w)) => w, Ok(None) => return, Err(_) => { news(News::Idle); showing = false; continue } };
        let r = tokio::select! {
            r = work(&mut link, &wishes, wish, &dir, &news) => r,
            _ = stop.notified() => Ok(Some(News::Idle)),
        };
        showing = true;
        match r { Ok(Some(n)) => news(n), Ok(None) => {} Err(e) => { tracing::info!("transfer file: {e:#}"); news(News::Failed(capital(&format!("{e:#}")))); } }
    }
}

async fn work(link: &mut watch::Receiver<Option<Line>>, waiting: &UnboundedReceiver<Wish>, wish: Wish, dir: &Path, news: &(impl Fn(News) + Send + Sync)) -> Result<Option<News>> {
    let id = u64::from_le_bytes(rf_net::SecretKey::generate().to_bytes()[..8].try_into()?);
    let meter = Meter::new();
    let sending = matches!(wish, Wish::Send(_) | Wish::Give(_));
    let tell = |name: &str, done: u64, total: u64| news(News::Moving { sending, name: name.into(), done, total: total.max(done), speed: meter.read(done), waiting: waiting.len() });
    let (load, mut inbox) = match &wish {
        Wish::Send(chosen) => {
            let c = chosen.clone();
            (Some(tokio::task::spawn_blocking(move || Load::of(&c)).await??), None)
        }
        Wish::Give(files) => (Some(Load::given(files)?), None),
        Wish::Fetch { .. } => (None, Some(Inbox::new(dir.into(), true))),
        Wish::Reveal => (None, None),
    };
    let mut last = None;
    loop {
        let line = link.wait_for(|l| l.as_ref().is_some_and(|l| Some(l.conn.stable_id()) != last)).await.context("sesi berakhir")?.clone().context("sesi berakhir")?;
        last = Some(line.conn.stable_id());
        let r = async {
            let (tx, mut rx) = line.conn.open_bi().await?;
            let mut out = Out::new(tx);
            match (&wish, &load, &mut inbox) {
                (_, Some(load), _) => {
                    write_msg(&mut out.tx, &Errand::Send { id }).await?;
                    push(&line, &mut out, rx, load, &tell).await?;
                    Ok(Some(News::Done { what: load.label(), skipped: load.skipped.load(Relaxed), place: None }))
                }
                (Wish::Fetch { folder }, _, Some(inbox)) => {
                    if inbox.item == 0 && inbox.part.is_none() { news(News::Choosing); }
                    write_msg(&mut out.tx, &Errand::Fetch { id, folder: *folder }).await?;
                    if !pull(&mut out, &mut rx, inbox, &tell).await? { return Ok(Some(News::Idle)); }
                    Ok(Some(News::Done { what: inbox.label(), skipped: inbox.skipped, place: inbox.first.clone() }))
                }
                _ => { write_msg(&mut out.tx, &Errand::Reveal).await?; out.finish(); Ok(None) }
            }
        }.await;
        match r {
            // Yang mati sambungannya, bukan kirimannya.
            Err(e) if line.conn.close_reason().is_some() => { tracing::info!("transfer menunggu sambungan: {e:#}"); news(News::Paused); }
            r => return r,
        }
    }
}

/// Menampilkan file di pengelola file sistem.
#[cfg(not(target_os = "android"))]
pub fn reveal(p: &Path) {
    #[cfg(windows)]
    let r = { use std::os::windows::process::CommandExt; std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", p.display())).spawn() };
    #[cfg(not(windows))]
    let r = std::process::Command::new("open").arg("-R").arg(p).spawn();
    if let Err(e) = r { tracing::warn!("membuka folder: {e}"); }
}

// ---------------------------------------------------------------- sisi host

#[cfg(not(target_os = "android"))]
pub use host::{Office, serve};

#[cfg(not(target_os = "android"))]
mod host {
    use super::*;
    use crate::clip::{self, Board, Side};
    use crate::control::Control;
    use crate::store;
    use rf_net::EndpointId;
    use std::sync::OnceLock;
    use tokio::sync::Mutex as Slot;

    /// Kiriman yang belum selesai bertahan di sini selama sesinya terputus.
    #[derive(Default)]
    pub struct Office {
        inbox: Slot<Option<(EndpointId, u64, Inbox)>>,
        outbox: Slot<Option<(EndpointId, u64, Arc<Load>)>>,
        /// Milik tamu yang mana, kabarnya, dan kiriman terakhir yang tiba.
        seen: Mutex<Option<(EndpointId, String, Option<PathBuf>)>>,
        /// Untuk pengujian: folder tujuan, pengganti pemilih file, dan pengganti clipboard.
        pub dir: OnceLock<PathBuf>,
        pub preset: OnceLock<Vec<PathBuf>>,
        pub board: OnceLock<Arc<dyn Board>>,
    }

    impl Office {
        /// Yang sedang atau terakhir dipindahkan tamu itu, untuk orang di PC ini.
        pub fn line(&self, who: EndpointId) -> String { self.seen.lock().unwrap().as_ref().filter(|s| s.0 == who).map(|s| s.1.clone()).unwrap_or_default() }
        fn say(&self, who: EndpointId, line: String, last: Option<PathBuf>) { *self.seen.lock().unwrap() = Some((who, line, last)); }

        /// Tamunya pergi dan tidak akan melanjutkan.
        pub async fn clear(&self) {
            self.inbox.lock().await.take();
            self.outbox.lock().await.take();
            self.seen.lock().unwrap().take();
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
            _ => {}
        }
        if !control.input() {
            match errand { Errand::Fetch { .. } => write_msg(&mut out.tx, &Parcel::Nothing { reason: DENIED.into() }).await?, _ => write_msg(&mut out.tx, &Receipt::Failed { reason: DENIED.into() }).await? }
            out.finish();
            return Ok(());
        }
        // Izin yang dicabut di tengah jalan menghentikan kirimannya juga.
        let revoked = async { while control.input() { sleep(Duration::from_millis(200)).await; } };
        match errand {
            Errand::Send { id } => {
                let mut slot = office.inbox.lock().await;
                if !slot.as_ref().is_some_and(|(k, i, _)| *k == key && *i == id) {
                    let dir = match office.dir.get() { Some(d) => d.clone(), None => store::downloads()? };
                    *slot = Some((key, id, Inbox::new(dir, false)));
                }
                let Some((_, _, inbox)) = slot.as_mut() else { return Ok(()) };
                let tell = |name: &str, done: u64, total: u64| office.say(key, format!("Menerima {name}, {}%", percent(done, total)), None);
                let r = tokio::select! { r = pull(&mut out, &mut rx, inbox, &tell) => r, _ = revoked => {
                    let _ = write_msg(&mut out.tx, &Receipt::Failed { reason: DENIED.into() }).await;
                    out.finish();
                    Err(anyhow::anyhow!(DENIED))
                } };
                match &r {
                    Ok(_) => office.say(key, format!("Diterima: {}", inbox.label()), inbox.first.clone()),
                    // Disimpan untuk dilanjutkan.
                    Err(_) if line.conn.close_reason().is_some() => return r.map(drop),
                    Err(_) => office.say(key, String::new(), None),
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
                let tell = |name: &str, done: u64, total: u64| office.say(key, format!("Mengirim {name}, {}%", percent(done, total)), None);
                let r = tokio::select! { r = push(line, &mut out, rx, &load, &tell) => r, _ = revoked => Err(anyhow::anyhow!(DENIED)) };
                match &r {
                    Ok(()) => office.say(key, format!("Diambil: {}", load.label()), None),
                    Err(_) if line.conn.close_reason().is_some() => return r,
                    Err(_) => office.say(key, String::new(), None),
                }
                *slot = None;
                r
            }
            Errand::Reveal => {
                let last = office.seen.lock().unwrap().as_ref().filter(|s| s.0 == key).and_then(|s| s.2.clone());
                if let Some(p) = last { reveal(&p); }
                out.finish();
                Ok(())
            }
            Errand::Copied(_) | Errand::Watch { .. } => unreachable!("sudah dijawab di atas"),
        }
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
    }
}
