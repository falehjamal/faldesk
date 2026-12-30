//! Kendali atas host, terpisah dari cara layar ditangkap supaya bisa dipakai di
//! semua sistem.
use crate::trust::{Known, Trust};
use anyhow::{Result, bail, ensure};
use rf_net::{Connection, ConnectionError, EndpointId, Route, path};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// Kode tutup koneksi: viewer tidak boleh menyambung ulang sendiri.
pub const CLOSE_REPLACED: u32 = 1;
pub const CLOSE_KICKED: u32 = 3;
/// Permintaan izin yang tidak dijawab selama ini dianggap ditolak.
pub const ASK_TIME: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub enum Source { Screen(usize), Synthetic(Duration) }

/// Kendali atas host yang sedang berjalan; semuanya berlaku seketika.
pub struct Control {
    pin: Mutex<String>,
    input: AtomicBool,
    open: AtomicBool,
    /// Ada yang menampilkan permintaan izin ke orang di PC ini.
    askable: AtomicBool,
    guest: Mutex<Option<Guest>>,
    request: Mutex<Option<Waiting>>,
    trust: Mutex<Trust>,
    #[cfg(not(target_os = "android"))]
    pub files: crate::files::Office,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    changed: Box<dyn Fn() + Send + Sync>,
}

/// Viewer yang sedang terhubung.
#[derive(Clone)]
pub struct Guest { pub name: String, pub since: Instant, pub(crate) conn: Connection }

impl Guest { pub fn path(&self) -> Option<rf_net::Path> { path(&self.conn) } }

/// Viewer yang menunggu izin orang di PC ini. `no` membedakannya dari
/// permintaan berikutnya, supaya jawaban tidak salah alamat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request { pub no: u64, pub name: String, pub route: Option<Route>, pub until: Instant }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer { No, Once, /** Berikutnya langsung masuk. */ Always }

pub(crate) struct Waiting { ask: Request, reply: oneshot::Sender<Answer> }

// Hanya host yang memakai semuanya, dan Android tidak punya host.
#[cfg_attr(target_os = "android", allow(dead_code))]
impl Control {
    /// `changed` dipanggil saat viewer datang, pergi, atau meminta izin.
    pub fn new(pin: String, input: bool, trust: Trust, changed: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            pin: Mutex::new(pin), input: input.into(), open: true.into(), askable: false.into(),
            guest: Mutex::new(None), request: Mutex::new(None), trust: Mutex::new(trust), #[cfg(not(target_os = "android"))] files: Default::default(), changed: Box::new(changed),
        })
    }

    pub fn pin(&self) -> String { self.pin.lock().unwrap().clone() }
    pub fn set_pin(&self, pin: String) { *self.pin.lock().unwrap() = pin; }
    pub fn input(&self) -> bool { self.input.load(Relaxed) }
    pub fn set_input(&self, on: bool) { self.input.store(on, Relaxed); }
    pub fn open(&self) -> bool { self.open.load(Relaxed) }
    pub fn set_askable(&self, on: bool) { self.askable.store(on, Relaxed); }
    pub fn guest(&self) -> Option<Guest> { self.guest.lock().unwrap().clone() }
    pub fn request(&self) -> Option<Request> { self.request.lock().unwrap().as_ref().map(|w| w.ask.clone()) }

    /// Login yang tersimpan di PC ini, yang terbaru dulu.
    pub fn known(&self) -> Vec<Known> { self.trust.lock().unwrap().list().to_vec() }
    pub fn forget(&self, key: EndpointId) { self.trust.lock().unwrap().forget(key); (self.changed)(); }

    /// Menutup pintu juga mengakhiri sesi yang sedang berjalan.
    pub fn set_open(&self, on: bool) {
        self.open.store(on, Relaxed);
        if !on {
            self.kick();
            self.trust.lock().unwrap().end_all_once();
            // Melepas pengirimnya sama dengan menolak.
            drop(self.request.lock().unwrap().take());
        }
        (self.changed)();
    }

    pub fn kick(&self) {
        let Some(g) = self.guest() else { return };
        self.trust.lock().unwrap().end_once(g.conn.remote_id());
        g.conn.close(CLOSE_KICKED.into(), b"diakhiri host");
    }

    pub fn answer(&self, no: u64, a: Answer) {
        let w = self.request.lock().unwrap().take_if(|w| w.ask.no == no);
        if let Some(w) = w { let _ = w.reply.send(a); (self.changed)(); }
    }

    // -------------------------------------------------------- dipakai host

    fn is_here(&self, key: EndpointId) -> bool { self.guest.lock().unwrap().as_ref().is_some_and(|g| g.conn.remote_id() == key) }

    /// Boleh masuk tanpa PIN dan tanpa bertanya.
    pub(crate) fn lets_in(&self, key: EndpointId) -> bool {
        let here = self.is_here(key);
        self.trust.lock().unwrap().lets_in(key, here, Instant::now())
    }

    pub(crate) fn saved(&self, key: EndpointId) -> bool { self.trust.lock().unwrap().saved(key) }
    pub(crate) fn save(&self, name: &str, key: EndpointId) { self.trust.lock().unwrap().save(name, key); }

    /// `Ok` bila tidak ada permintaan lain yang sedang menunggu jawaban.
    pub(crate) fn can_ask(&self) -> Result<MutexGuard<'_, Option<Waiting>>> {
        ensure!(self.askable.load(Relaxed), "PC tujuan hanya menerima PIN");
        let r = self.request.lock().unwrap();
        ensure!(r.is_none(), "PC tujuan sedang menjawab permintaan lain, coba lagi sebentar");
        Ok(r)
    }

    /// Bertanya ke orang di PC ini, sampai dijawab, dibatalkan, atau terlalu lama.
    pub(crate) async fn ask(&self, name: &str, conn: &Connection) -> Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let (no, until, (reply, answered)) = (NEXT.fetch_add(1, Relaxed), Instant::now() + ASK_TIME, oneshot::channel());
        *self.can_ask()? = Some(Waiting { ask: Request { no, name: name.into(), route: path(conn).map(|p| p.route), until }, reply });
        let _done = Withdraw(self, no);
        (self.changed)();
        let a = tokio::select! {
            a = answered => a.unwrap_or(Answer::No),
            _ = conn.closed() => bail!("permintaan dibatalkan"),
            _ = tokio::time::sleep_until(until.into()) => bail!("tidak ada yang menjawab di PC tujuan"),
        };
        let (key, mut t) = (conn.remote_id(), self.trust.lock().unwrap());
        match a { Answer::No => bail!("permintaan ditolak di PC tujuan"), Answer::Once => t.allow_once(key, Instant::now()), Answer::Always => t.save(name, key) }
        Ok(())
    }

    pub(crate) fn enter(&self, g: Guest) {
        let key = g.conn.remote_id();
        let old = self.guest.lock().unwrap().replace(g);
        if let Some(old) = old {
            // Viewer yang sama menyambung ulang: izinnya tetap berlaku.
            if old.conn.remote_id() != key { self.trust.lock().unwrap().end_once(old.conn.remote_id()); }
            old.conn.close(CLOSE_REPLACED.into(), b"digantikan viewer lain");
        }
        (self.changed)();
    }

    pub(crate) fn leave(&self, conn: &Connection) {
        self.guest.lock().unwrap().take_if(|g| g.conn.stable_id() == conn.stable_id());
        let key = conn.remote_id();
        if !self.is_here(key) {
            let mut t = self.trust.lock().unwrap();
            // Pamit berarti selesai; selain itu jaringannya yang putus.
            if let Some(ConnectionError::ApplicationClosed(_)) = conn.close_reason() { t.end_once(key); } else { t.dropped(key, Instant::now()); }
        }
        (self.changed)();
    }
}

/// Menarik permintaan yang sudah tidak ditunggu siapa pun.
struct Withdraw<'a>(&'a Control, u64);
impl Drop for Withdraw<'_> { fn drop(&mut self) { self.0.answer(self.1, Answer::No); } }

/// Mikrodetik sejak program mulai, untuk menandai waktu capture.
pub fn now_us() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
}
