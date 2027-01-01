//! Izin melihat dan menggerakkan layar Wayland, lewat xdg-desktop-portal. Orang di
//! komputer ini menyetujuinya sekali di dialog milik desktopnya; sesudah itu izinnya
//! dipakai lagi lewat kode pemulihan, supaya bisa dihubungi tanpa ada orang.
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;
use std::env::var_os;
use std::os::fd::{IntoRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, Proxy, connection::Builder};
use zbus::Message;
use zbus::zvariant::{OwnedFd as BusFd, OwnedObjectPath, OwnedValue, StructureBuilder, Value};

const DESK: &str = "org.freedesktop.portal.Desktop";
const AT: &str = "/org/freedesktop/portal/desktop";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
const CAST: &str = "org.freedesktop.portal.ScreenCast";
const KEYBOARD: u32 = 1;
const POINTER: u32 = 2;
const MONITOR: u32 = 1;
const KEY_UNKNOWN: i32 = 240;
/// Kursornya digambar pengendali, sama seperti di X11.
const NO_CURSOR: u32 = 1;
/// Izinnya berlaku sampai dicabut.
const FOREVER: u32 = 2;
/// Yang masih diingat dijawab seketika. Selebihnya berarti desktopnya bertanya, padahal
/// mungkin tidak ada orang di sini.
const PATIENCE: Duration = Duration::from_secs(30);
const PEOPLE: Duration = Duration::from_secs(300);

type Map = HashMap<String, OwnedValue>;
type Options = HashMap<&'static str, Value<'static>>;

/// Satu bentuk untuk semua pesan, supaya kode pengirimnya tidak digandakan kompiler untuk tiap pesan.
fn call(p: &Proxy, what: &str, body: Vec<Value<'static>>) -> zbus::Result<Message> {
    p.call_method(what, &body.into_iter().fold(StructureBuilder::new(), |b, v| b.append_field(v)).build()?)
}
fn no() -> Value<'static> { Options::new().into() }

/// Tempat mengingat izinnya; diisi aplikasi saat dibuka. Isinya jenis alat yang
/// diizinkan dan kode pemulihan, yang diganti portal setiap kali dipakai.
pub static KEEP: OnceLock<PathBuf> = OnceLock::new();

/// Sesi desktopnya Wayland, bukan X11.
pub fn wayland() -> bool {
    static IS: LazyLock<bool> = LazyLock::new(|| match var_os("XDG_SESSION_TYPE") {
        Some(t) if t == "wayland" => true,
        Some(t) if t == "x11" => false,
        _ => var_os("WAYLAND_DISPLAY").is_some(),
    });
    *IS
}

/// Desktopnya bisa memberi izin. wlroots dan Hyprland, misalnya, hanya bisa membagi layar.
/// Ditanyakan sekali di latar belakang, karena portalnya bisa perlu waktu untuk bangun.
pub fn possible() -> bool {
    static CAN: LazyLock<Arc<AtomicBool>> = LazyLock::new(|| {
        let can = Arc::new(AtomicBool::new(false));
        let c = can.clone();
        thread::spawn(move || match devices() {
            Ok(d) => c.store(d & (KEYBOARD | POINTER) != 0 && crate::pipe::available(), Relaxed),
            Err(e) => tracing::info!("portal desktop: {e:#}"),
        });
        can
    });
    CAN.load(Relaxed)
}

fn devices() -> Result<u32> { Ok(Proxy::new(&Connection::session()?, DESK, AT, REMOTE)?.get_property("AvailableDeviceTypes")?) }

#[derive(Default)]
struct State { live: Weak<Session>, /** Desktop yang tidak bisa mengingat izin: sesinya ditahan selama FalDesk terbuka. */ held: Option<Arc<Session>> }
static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
/// Hanya satu yang boleh membuka sesi, karena kode pemulihannya sekali pakai.
static OPENING: Mutex<()> = Mutex::new(());
/// Selagi portal menyiapkan aliran gambar, tidak boleh ada koneksi kami yang putus. Koneksi yang putus membuatnya
/// mengunci semua sesi, termasuk yang sedang disiapkan, lalu keduanya saling menunggu sampai 25 detik. Isinya
/// nama koneksi yang sudah ditutup, tapi mungkin belum selesai dibereskan portal.
static GONE: Mutex<Vec<String>> = Mutex::new(vec![]);
static ASKING: AtomicBool = AtomicBool::new(false);

fn kept() -> Option<(u32, String)> {
    let all = std::fs::read_to_string(KEEP.get()?).ok()?;
    let (devices, token) = all.trim().split_once(' ')?;
    Some((devices.parse().ok()?, token.into()))
}

fn keep(what: Option<(u32, &str)>) {
    let Some(at) = KEEP.get() else { return };
    let r = match what { Some((d, t)) => std::fs::write(at, format!("{d} {t}")), None if at.exists() => std::fs::remove_file(at), None => Ok(()) };
    if let Err(e) = r { tracing::warn!("mengingat izin layar: {e}"); }
}

/// Alat yang boleh digerakkan, atau `None` bila layarnya belum diizinkan dilihat.
pub fn allowed() -> Option<u32> {
    let s = STATE.lock().unwrap();
    let now = s.held.clone().or_else(|| s.live.upgrade()).filter(|s| !s.closed()).map(|s| s.devices);
    drop(s);
    now.or_else(|| kept().map(|k| k.0))
}

pub fn may_control() -> bool { allowed().is_some_and(|d| d & (KEYBOARD | POINTER) == KEYBOARD | POINTER) }

/// Meminta izin kepada orang di komputer ini, tanpa menunggu jawabannya.
pub fn ask() {
    if ASKING.swap(true, Relaxed) { return; }
    thread::spawn(|| {
        match open(PEOPLE, true) { Ok(_) => tracing::info!("layar diizinkan"), Err(e) => tracing::warn!("izin layar: {e:#}") }
        ASKING.store(false, Relaxed);
    });
}

/// Sesi yang sedang dipakai menangkap layar.
pub fn live() -> Option<Arc<Session>> { STATE.lock().unwrap().live.upgrade().filter(|s| !s.closed()) }

/// Sesi baru untuk menangkap layar. Saat tamunya berganti, dua tangkapan sempat berjalan bersamaan. Bila
/// memakai sesi yang sama, yang kedua tidak mendapat gambar sampai ada yang berubah di layar.
pub fn session() -> Result<Arc<Session>> {
    /// Kapan desktopnya terakhir bertanya tanpa ada yang menjawab. Dialognya tidak boleh muncul terus.
    static ALONE: Mutex<Option<Instant>> = Mutex::new(None);
    ensure!(allowed().is_some(), "layarnya belum diizinkan dibagikan");
    let mut alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    ensure!(alone.is_none_or(|t| t.elapsed() > PATIENCE), "desktopnya meminta izin lagi, tapi tidak ada yang menjawab");
    let began = Instant::now();
    open(PATIENCE, false).inspect_err(|_| if began.elapsed() >= PATIENCE { *alone = Some(Instant::now()); })
}

/// `fresh`: tanyakan dari awal, karena izin yang sekarang mungkin hanya untuk melihat.
fn open(limit: Duration, fresh: bool) -> Result<Arc<Session>> {
    let _one = OPENING.lock().unwrap_or_else(|e| e.into_inner());
    let old = live();
    let known = kept().map(|k| k.1).filter(|_| !fresh);
    // Tanpa ingatan hanya sesi yang ditahan itu yang bisa dipakai, tanpa bertanya lagi.
    if let Some(s) = old.as_ref().filter(|_| !fresh && known.is_none()) { return Ok(s.clone()); }
    let (s, token) = Session::new(known, limit)?;
    let s = Arc::new(s);
    // Tangkapan yang sedang berjalan pindah sendiri ke izin yang baru.
    if let Some(o) = old.filter(|_| fresh) { o.over.store(true, Relaxed); }
    let mut all = STATE.lock().unwrap();
    all.held = None;
    all.live = Arc::downgrade(&s);
    match token { Some(t) => keep(Some((s.devices, &t))), None => { keep(None); all.held = Some(s.clone()); } }
    Ok(s)
}

/// Izin yang sedang berlaku. Desktopnya mengakhirinya saat koneksi ini ditutup.
pub struct Session { c: Connection, at: OwnedObjectPath, pub node: u32, devices: u32, over: Arc<AtomicBool>, acts: mpsc::Sender<Act> }

impl Session {
    fn new(token: Option<String>, limit: Duration) -> Result<(Self, Option<String>)> {
        // Portal yang macet tidak boleh menahan input selamanya.
        let c = Builder::session()?.method_timeout(Duration::from_secs(20)).build()?;
        // Supaya izinnya diingat atas nama FalDesk, dari mana pun ia dibuka. Portal lama belum mengenalnya.
        if let Err(e) = call(&Proxy::new(&c, DESK, AT, "org.freedesktop.host.portal.Registry")?, "Register", vec!["faldesk".into(), no()]) { tracing::debug!("mendaftar ke portal: {e}"); }
        let quick = Duration::from_secs(20);
        let made = answer(&c, REMOTE, "CreateSession", quick, vec![], vec![("session_handle_token", "faldesk".into())])?;
        let at: String = get(&made, "session_handle").context("portal tidak memberi sesi")?;
        let at = OwnedObjectPath::try_from(at)?;
        let this = || Value::from(at.clone().into_inner());
        let mut want: Vec<(&'static str, Value<'static>)> = vec![("types", (KEYBOARD | POINTER).into()), ("persist_mode", FOREVER.into())];
        if let Some(t) = token { want.push(("restore_token", t.into())); }
        answer(&c, REMOTE, "SelectDevices", quick, vec![this()], want)?;
        answer(&c, CAST, "SelectSources", quick, vec![this()], vec![("types", MONITOR.into()), ("cursor_mode", NO_CURSOR.into())])?;
        let over = Arc::new(AtomicBool::new(false));
        let mut closed = Proxy::new(&c, DESK, &at, "org.freedesktop.portal.Session")?.receive_signal("Closed")?;
        let o = over.clone();
        thread::spawn(move || { closed.next(); o.store(true, Relaxed); });
        // Mulai dari sini, apa pun yang gagal harus menutup koneksinya supaya thread di atas ikut selesai.
        let (acts, todo) = mpsc::channel();
        let mut s = Self { at: at.clone(), c, node: 0, devices: 0, over, acts };
        let given = answer(&s.c, REMOTE, "Start", limit, vec![this(), "".into()], vec![]).inspect_err(|e| if e.is::<Refused>() { keep(None); })?;
        s.devices = get(&given, "devices").unwrap_or(0);
        let streams: Vec<(u32, Map)> = get(&given, "streams").unwrap_or_default();
        let Some((node, about)) = streams.into_iter().next() else { keep(None); bail!("layarnya tidak ikut dibagikan") };
        s.node = node;
        // Ukuran di mata desktopnya bisa berbeda dari jumlah pikselnya.
        let (c, at, size) = (s.c.clone(), s.at.clone(), get(&about, "size"));
        thread::spawn(move || perform(c, at, node, size, todo));
        Ok((s, get::<String>(&given, "restore_token").filter(|t| !t.is_empty())))
    }

    pub fn closed(&self) -> bool { self.over.load(Relaxed) }

    /// Sambungan ke PipeWire yang hanya melihat layar ini.
    pub fn video(&self) -> Result<RawFd> {
        let mut gone = GONE.lock().unwrap_or_else(|e| e.into_inner());
        if !gone.is_empty() {
            let bus = Proxy::new(&self.c, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus")?;
            let end = Instant::now() + Duration::from_secs(1);
            for name in gone.drain(..) {
                while Instant::now() < end && call(&bus, "NameHasOwner", vec![name.clone().into()])?.body().deserialize()? { thread::sleep(Duration::from_millis(2)); }
            }
            // Portal mengerjakan kabar putus dan pertanyaan ini berurutan, jadi jawabannya berarti sudah beres.
            call(&Proxy::new(&self.c, DESK, AT, "org.freedesktop.DBus.Properties")?, "Get", vec![CAST.into(), "version".into()])?;
        }
        let fd: BusFd = call(&Proxy::new(&self.c, DESK, AT, CAST)?, "OpenPipeWireRemote", vec![self.at.clone().into_inner().into(), no()])?.body().deserialize()?;
        Ok(OwnedFd::from(fd).into_raw_fd())
    }

    /// Dikerjakan thread sendiri, jadi pemanggilnya tidak pernah menunggu portal.
    pub fn act(&self, a: Act) { let _ = self.acts.send(a); }

    /// Menyalakan layar yang padam, seperti saat mouse digerakkan. Hanya ke kanan: kembali ke sudut
    /// kiri atas membuka ikhtisar GNOME. Tombol tanpa arti ikut ditekan, karena di komputer tanpa
    /// keyboard aplikasi baru mengenal keyboard setelah tombol pertama, yang hilang untuknya.
    pub fn nudge(&self) { for a in [Act::Nudge, Act::Key(KEY_UNKNOWN, true), Act::Key(KEY_UNKNOWN, false)] { self.act(a); } }
}

/// Satu gerakan, dengan kode tombol Linux. `Point`: bagian dari lebar dan tinggi layarnya, lalu ukuran
/// pikselnya bila desktopnya tidak menyebut ukuran. `Wheel`: ke samping atau tidak, dan positif berarti ke
/// bawah atau ke kanan.
#[derive(Debug, Clone, Copy)]
pub enum Act { Point((f64, f64), (i32, i32)), /** Satu langkah ke kanan. */ Nudge, Button(i32, bool), Wheel(bool, i32), Key(i32, bool), /** Keysym. */ Letter(i32) }

/// Portal mengerjakan tiap panggilan di thread berbeda, jadi yang berikutnya baru boleh
/// dikirim setelah yang ini dijawab. Tanpa itu klik dan ketikan tertukar urutannya.
fn perform(c: Connection, at: OwnedObjectPath, node: u32, size: Option<(i32, i32)>, acts: mpsc::Receiver<Act>) {
    let Ok(p) = Proxy::new(&c, DESK, AT, REMOTE) else { return };
    let (mut next, mut notch) = (None, None);
    while let Some(a) = next.take().or_else(|| acts.recv().ok()) {
        if let Act::Point(..) = a {
            next = acts.try_recv().ok();
            // Kalau portalnya lambat, hanya letak terakhir yang berarti.
            if let Some(Act::Point(..)) = next { continue; }
        }
        let began = Instant::now();
        let tell = |what, rest: &[Value<'static>]| call(&p, what, [at.clone().into_inner().into(), no()].into_iter().chain(rest.iter().filter_map(|v| v.try_clone().ok())).collect());
        let r = match a {
            Act::Point((x, y), pixels) => {
                let (w, h) = size.unwrap_or(pixels);
                tell("NotifyPointerMotionAbsolute", &[node.into(), (x * (w - 1).max(0) as f64 + 0.5).into(), (y * (h - 1).max(0) as f64 + 0.5).into()])
            }
            Act::Nudge => tell("NotifyPointerMotion", &[1.0.into(), 0.0.into()]),
            Act::Button(code, down) => tell("NotifyPointerButton", &[code.into(), (down as u32).into()]),
            Act::Wheel(across, steps) => tell("NotifyPointerAxisDiscrete", &[(across as u32).into(), (steps * *notch.get_or_insert_with(|| notch_of(&c))).into()]),
            Act::Key(code, down) => tell("NotifyKeyboardKeycode", &[code.into(), (down as u32).into()]),
            Act::Letter(sym) => tell("NotifyKeyboardKeysym", &[sym.into(), 1u32.into()]).and_then(|_| tell("NotifyKeyboardKeysym", &[sym.into(), 0u32.into()])),
        };
        tracing::trace!("{a:?} dalam {:?}", began.elapsed());
        if let Err(e) = r { tracing::debug!("{a:?}: {e}"); }
    }
}

/// Besar satu takik roda. Portal KDE meneruskan hitungan takik mentah-mentah sebagai jarak, padahal XWayland
/// dan Qt menganggap satu takik berjarak 10, jadi tanpa ini rodanya nyaris tidak bergerak. Di GNOME tidak ada
/// KWin yang menjawab.
fn notch_of(c: &Connection) -> i32 {
    let about = Proxy::new(c, "org.kde.KWin", "/KWin", "org.kde.KWin").and_then(|p| p.call::<_, _, String>("supportInformation", &()));
    if about.is_ok_and(|a| raw_wheel(&a)) { 10 } else { 1 }
}

/// Masih begitu sampai Plasma 6.8, dan sudah benar di kode sesudahnya (6.8.80 ke atas). Versi yang tidak
/// terbaca dianggap benar: roda yang lambat lebih baik daripada yang melompat sepuluh kali lipat.
fn raw_wheel(about: &str) -> bool {
    let Some(v) = about.split("KWin version: ").nth(1).and_then(|v| v.split_whitespace().next()) else { return false };
    let v: Vec<u32> = v.split('.').map_while(|n| n.parse().ok()).collect();
    v.len() >= 2 && v < vec![6, 8, 80]
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut gone = GONE.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(p) = Proxy::new(&self.c, DESK, &self.at, "org.freedesktop.portal.Session") { let _ = p.call_noreply("Close", &()); }
        gone.extend(self.c.unique_name().map(|n| n.to_string()));
        let _ = self.c.clone().close();
    }
}

/// Orang di komputer ini menolak, atau menutup dialognya.
#[derive(Debug)]
struct Refused;
impl std::fmt::Display for Refused { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("tidak diizinkan di komputer ini") } }
impl std::error::Error for Refused {}

fn get<T: TryFrom<OwnedValue>>(m: &Map, key: &str) -> Option<T> { m.get(key)?.try_clone().ok()?.try_into().ok() }

/// Portal menjawab lewat sinyal, yang harus didengarkan sebelum permintaannya dikirim.
/// `body`: yang mendahului pilihannya.
fn answer(c: &Connection, on: &str, what: &str, limit: Duration, mut body: Vec<Value<'static>>, options: Vec<(&'static str, Value<'static>)>) -> Result<Map> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let token = format!("faldesk{}", NEXT.fetch_add(1, Relaxed));
    let me = c.unique_name().context("bus tanpa nama")?.trim_start_matches(':').replace('.', "_");
    let mut signal = Proxy::new(c, DESK, format!("{AT}/request/{me}/{token}"), "org.freedesktop.portal.Request")?.receive_signal("Response")?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || { let _ = tx.send(signal.next()); });
    let mut all: Options = options.into_iter().collect();
    all.insert("handle_token", token.into());
    body.push(all.into());
    let asked = call(&Proxy::new(c, DESK, AT, on)?, what, body).with_context(|| format!("portal {what}"));
    let heard = asked.and_then(|_| rx.recv_timeout(limit).ok().flatten().with_context(|| format!("portal {what} tidak menjawab")));
    // Yang masih menunggu sinyal baru berhenti bila koneksinya ditutup.
    let heard = heard.inspect_err(|_| { let _ = c.clone().close(); })?;
    let (code, results): (u32, Map) = heard.body().deserialize()?;
    if code == 1 { return Err(Refused.into()); }
    ensure!(code == 0, "portal {what} gagal");
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_is_scaled_only_where_kde_forgets_to() {
        for (v, raw) in [("6.0.0", true), ("6.6.7", true), ("6.8.5", true), ("6.8.80", false), ("6.9.0", false), ("6.10.1", false), ("7.0.0", false), ("entah", false)] {
            assert_eq!(raw_wheel(&format!("Version\n=======\nKWin version: {v}\nQt Version: 6.10.2\n")), raw, "{v}");
        }
        assert!(!raw_wheel(""));
    }
}
