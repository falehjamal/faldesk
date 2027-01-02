//! Kendali atas host, terpisah dari cara layar ditangkap supaya bisa dipakai di
//! semua sistem.
use crate::trust::{Known, Trust};
use anyhow::{Result, bail, ensure};
use rf_net::{Connection, ConnectionError, EndpointId, Live, Route, path};
use rf_proto::msg::System;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, watch};

/// Kode tutup koneksi: viewer tidak boleh menyambung ulang sendiri.
pub const CLOSE_REPLACED: u32 = 1;
pub const CLOSE_KICKED: u32 = 3;
/// Sebanyak ini yang bisa tersambung bersamaan. Tiap tamu punya encoder sendiri.
pub const MOST_GUESTS: usize = 5;
/// Permintaan izin yang tidak dijawab selama ini dianggap ditolak.
pub const ASK_TIME: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub enum Source { Screen(usize), Synthetic(Duration) }

/// Kendali atas host yang sedang berjalan; semuanya berlaku seketika.
pub struct Control {
    pin: Mutex<String>,
    /// Password permanen, sudah diolah `pair::stretch`.
    password: Mutex<Option<String>>,
    input: AtomicBool,
    open: AtomicBool,
    /// Ada yang menampilkan permintaan izin ke orang di PC ini.
    askable: AtomicBool,
    /// Yang sedang tersambung, yang paling lama dulu.
    guests: Mutex<Vec<Guest>>,
    /// Tamu pertama, untuk dilaporkan ke server; hanya diubah selagi `guests` dikunci.
    live: watch::Sender<Option<Live>>,
    request: Mutex<Option<Waiting>>,
    trust: Mutex<Trust>,
    #[cfg(not(target_os = "android"))]
    pub files: crate::files::Office,
    #[cfg(not(target_os = "android"))]
    dark: Mutex<Dark>,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    changed: Box<dyn Fn() + Send + Sync>,
}

/// Layar hitam: boleh atau tidak, serta siapa yang sedang memintanya dan penutupnya.
/// Penutupnya kosong bila yang dibagikan bukan layar sungguhan.
#[cfg(not(target_os = "android"))]
#[derive(Default)]
struct Dark { allowed: bool, on: Option<(EndpointId, Option<Cover>)> }

/// Lewat pembantu bila ada, karena ia bisa menutupi menu Start dan pemberitahuan juga.
#[cfg(not(target_os = "android"))]
#[allow(dead_code)] // Hanya disimpan; melepasnya menampilkan layarnya lagi.
enum Cover { Own(rf_media::cover::Cover), #[cfg(windows)] Far(crate::agent::FarCover) }

/// Viewer yang sedang terhubung.
#[derive(Clone)]
pub struct Guest { pub name: String, pub since: Instant, pub(crate) from: System, pub(crate) conn: Connection }

impl Guest {
    pub fn path(&self) -> Option<rf_net::Path> { path(&self.conn) }
    pub fn key(&self) -> EndpointId { self.conn.remote_id() }
    /// Membedakannya dari tamu lain, juga dari sambungannya sendiri yang berikutnya.
    pub fn no(&self) -> u64 { self.conn.stable_id() as u64 }
}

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
            pin: Mutex::new(pin), password: Mutex::default(), input: input.into(), open: true.into(), askable: false.into(),
            guests: Mutex::default(), live: watch::Sender::new(None), request: Mutex::new(None), trust: Mutex::new(trust), #[cfg(not(target_os = "android"))] files: Default::default(), #[cfg(not(target_os = "android"))] dark: Default::default(), changed: Box::new(changed),
        })
    }

    pub fn pin(&self) -> String { self.pin.lock().unwrap().clone() }
    pub fn password(&self) -> Option<String> { self.password.lock().unwrap().clone() }
    pub fn set_password(&self, p: Option<String>) { *self.password.lock().unwrap() = p; }
    /// Tanpa PIN: hanya login yang tersimpan dan password permanen yang berlaku, misalnya di layar login Windows.
    pub(crate) fn login_only(&self) -> bool { self.pin.lock().unwrap().is_empty() }
    pub fn set_pin(&self, pin: String) { *self.pin.lock().unwrap() = pin; }
    pub fn input(&self) -> bool { self.input.load(Relaxed) }
    pub fn set_input(&self, on: bool) {
        self.input.store(on, Relaxed);
        #[cfg(not(target_os = "android"))]
        if !on { self.lighten(|_| true); }
    }
    pub fn open(&self) -> bool { self.open.load(Relaxed) }
    pub fn set_askable(&self, on: bool) { self.askable.store(on, Relaxed); }
    pub fn guests(&self) -> Vec<Guest> { self.guests.lock().unwrap().clone() }
    #[cfg(test)]
    pub fn guest(&self) -> Option<Guest> { self.guests().into_iter().next() }
    pub fn live(&self) -> watch::Receiver<Option<Live>> { self.live.subscribe() }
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

    /// Mengakhiri semua sesi.
    pub fn kick(&self) { for g in self.guests() { self.send_away(&g); } }

    /// Mengakhiri satu sesi; lihat [`Guest::no`].
    pub fn kick_one(&self, no: u64) { if let Some(g) = self.guests().iter().find(|g| g.no() == no) { self.send_away(g); } }

    fn send_away(&self, g: &Guest) {
        self.trust.lock().unwrap().end_once(g.key());
        g.conn.close(CLOSE_KICKED.into(), b"diakhiri host");
    }

    pub fn answer(&self, no: u64, a: Answer) {
        let w = self.request.lock().unwrap().take_if(|w| w.ask.no == no);
        if let Some(w) = w { let _ = w.reply.send(a); (self.changed)(); }
    }

    // -------------------------------------------------------- dipakai host

    pub(crate) fn is_here(&self, key: EndpointId) -> bool { self.guests.lock().unwrap().iter().any(|g| g.key() == key) }

    /// Masih ada tempat; yang menyambung ulang selalu boleh.
    pub(crate) fn room(&self, key: EndpointId) -> Result<()> { check_room(&self.guests.lock().unwrap(), key) }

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

    /// Gagal bila tempatnya keburu penuh.
    pub(crate) fn enter(&self, g: Guest) -> Result<()> {
        let key = g.key();
        let old = {
            let mut all = self.guests.lock().unwrap();
            check_room(&all, key)?;
            // Viewer yang sama menyambung ulang: izinnya tetap berlaku.
            let at = all.iter().position(|o| o.key() == key);
            let old = match at { Some(n) => Some(std::mem::replace(&mut all[n], g)), None => { all.push(g); None } };
            self.report(&all);
            old
        };
        if let Some(old) = old { old.conn.close(CLOSE_REPLACED.into(), b"digantikan sambungan baru"); }
        // Yang menghitamkan layar lalu jaringannya putus tidak ditunggu lagi begitu ada tamu lain.
        #[cfg(not(target_os = "android"))]
        self.lighten(|k| k != key && !self.is_here(k));
        (self.changed)();
        Ok(())
    }

    fn report(&self, all: &[Guest]) {
        let live = all.first().map(|g| Live { since: g.since, from: g.from, route: g.path().map_or(Route::Relay, |p| p.route) });
        self.live.send_if_modified(|l| std::mem::replace(l, live) != live);
    }

    /// Jalur salah satu tamu berganti.
    pub(crate) fn moved(&self) { self.report(&self.guests.lock().unwrap()); }

    /// `true` bila ia memang tamu, bukan yang ditolak di pintu.
    pub(crate) fn leave(&self, conn: &Connection) -> bool {
        let was = { let mut all = self.guests.lock().unwrap(); let n = all.len(); all.retain(|g| g.conn.stable_id() != conn.stable_id()); self.report(&all); n != all.len() };
        let key = conn.remote_id();
        if !self.is_here(key) {
            let mut t = self.trust.lock().unwrap();
            // Pamit berarti selesai; selain itu jaringannya yang putus.
            if let Some(ConnectionError::ApplicationClosed(_)) = conn.close_reason() { t.end_once(key); } else { t.dropped(key, Instant::now()); }
            drop(t);
            // Jaringan yang putus tidak boleh memperlihatkan layarnya: tetap hitam
            // sampai ia kembali, atau sampai orang di PC ini menekan Windows+L.
            #[cfg(not(target_os = "android"))]
            if !dropped(conn) { self.lighten(|k| k == key); }
        }
        (self.changed)();
        was
    }
}

#[cfg(not(target_os = "android"))]
impl Control {
    /// Mengizinkan yang mengendalikan menghitamkan monitor PC ini.
    pub fn set_dark_allowed(&self, on: bool) {
        self.dark.lock().unwrap().allowed = on;
        if !on { self.lighten(|_| true); }
    }

    /// Monitor sedang hitam atau tidak; `None` bila tidak bisa atau tidak boleh.
    pub(crate) fn dark(&self, real: bool) -> Option<bool> {
        let d = self.dark.lock().unwrap();
        (d.allowed && self.input() && (!real || rf_media::cover::possible())).then_some(d.on.is_some())
    }

    /// `real`: yang dibagikan layar sungguhan.
    pub(crate) fn darken(self: &Arc<Self>, g: &Guest, on: bool, real: bool) -> Result<()> {
        if !on { self.lighten(|_| true); return Ok(()); }
        if self.dark(real) != Some(false) { return Ok(()); }
        let me = Arc::downgrade(self);
        let locked = move || if let Some(c) = me.upgrade() { c.kick(); c.lighten(|_| true); };
        let cover = || -> Result<Cover> {
            #[cfg(windows)]
            if let Some(c) = crate::agent::FarCover::new(&g.name, locked.clone()) { return Ok(Cover::Far(c)); }
            Ok(Cover::Own(rf_media::cover::Cover::new(&g.name, locked)?))
        };
        let cover = if real { Some(cover()?) } else { None };
        let key = g.conn.remote_id();
        { let mut d = self.dark.lock().unwrap(); if d.allowed && self.input() { d.on = Some((key, cover)); } }
        // Sesinya bisa saja berakhir selagi penutupnya disiapkan.
        if !self.is_here(key) { self.lighten(|k| k == key); }
        Ok(())
    }

    /// Menampilkan layarnya lagi bila `whose` cocok dengan yang menghitamkannya.
    fn lighten(&self, whose: impl FnOnce(EndpointId) -> bool) { drop(self.dark.lock().unwrap().on.take_if(|d| whose(d.0))); }
}

fn check_room(all: &[Guest], key: EndpointId) -> Result<()> {
    ensure!(all.len() < MOST_GUESTS || all.iter().any(|g| g.key() == key), "PC tujuan sudah dikendalikan {MOST_GUESTS} orang");
    Ok(())
}

/// Jaringannya yang putus, jadi viewernya mungkin kembali.
#[cfg(not(target_os = "android"))]
pub(crate) fn dropped(c: &Connection) -> bool { matches!(c.close_reason(), Some(ConnectionError::TimedOut | ConnectionError::Reset)) }

/// Menarik permintaan yang sudah tidak ditunggu siapa pun.
struct Withdraw<'a>(&'a Control, u64);
impl Drop for Withdraw<'_> { fn drop(&mut self) { self.0.answer(self.1, Answer::No); } }

/// Mikrodetik sejak program mulai, untuk menandai waktu capture.
pub fn now_us() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
}
