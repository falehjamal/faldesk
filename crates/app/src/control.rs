//! Kendali atas host, terpisah dari cara layar ditangkap supaya bisa dipakai di
//! semua sistem.
use rf_net::{Connection, path};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Kode tutup koneksi: viewer tidak boleh menyambung ulang sendiri.
pub const CLOSE_REPLACED: u32 = 1;
pub const CLOSE_KICKED: u32 = 3;
#[derive(Clone)]
pub enum Source { Screen(usize), Synthetic(Duration) }

/// Kendali atas host yang sedang berjalan; semuanya berlaku seketika.
pub struct Control {
    pin: Mutex<String>,
    input: AtomicBool,
    open: AtomicBool,
    guest: Mutex<Option<Guest>>,
    #[cfg_attr(not(windows), allow(dead_code))]
    changed: Box<dyn Fn() + Send + Sync>,
}

/// Viewer yang sedang terhubung.
#[derive(Clone)]
pub struct Guest { pub name: String, pub since: Instant, pub(crate) conn: Connection }

impl Guest { pub fn path(&self) -> Option<rf_net::Path> { path(&self.conn) } }

// Hanya host yang memakai semuanya, dan host baru ada di Windows.
#[cfg_attr(not(windows), allow(dead_code))]
impl Control {
    /// `changed` dipanggil saat viewer datang atau pergi.
    pub fn new(pin: String, input: bool, changed: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { pin: Mutex::new(pin), input: input.into(), open: true.into(), guest: Mutex::new(None), changed: Box::new(changed) })
    }

    pub fn pin(&self) -> String { self.pin.lock().unwrap().clone() }
    pub fn set_pin(&self, pin: String) { *self.pin.lock().unwrap() = pin; }
    pub fn input(&self) -> bool { self.input.load(Relaxed) }
    pub fn set_input(&self, on: bool) { self.input.store(on, Relaxed); }
    pub fn open(&self) -> bool { self.open.load(Relaxed) }
    pub fn guest(&self) -> Option<Guest> { self.guest.lock().unwrap().clone() }

    /// Menutup pintu juga mengakhiri sesi yang sedang berjalan.
    pub fn set_open(&self, on: bool) {
        self.open.store(on, Relaxed);
        if !on { self.kick(); }
    }

    pub fn kick(&self) { if let Some(g) = self.guest() { g.conn.close(CLOSE_KICKED.into(), b"diakhiri host"); } }

    pub(crate) fn enter(&self, g: Guest) {
        let old = self.guest.lock().unwrap().replace(g);
        if let Some(old) = old { old.conn.close(CLOSE_REPLACED.into(), b"digantikan viewer lain"); }
        (self.changed)();
    }

    pub(crate) fn leave(&self, conn: &Connection) {
        let mut g = self.guest.lock().unwrap();
        if g.as_ref().is_some_and(|g| g.conn.stable_id() == conn.stable_id()) { *g = None; }
        drop(g);
        (self.changed)();
    }
}

/// Mikrodetik sejak program mulai, untuk menandai waktu capture.
pub fn now_us() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
}

