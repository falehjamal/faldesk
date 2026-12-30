//! Jembatan antara aplikasi Kotlin (`android/`) dan inti FalDesk.
//!
//! Kotlin memanggil fungsi `Java_..._Core_*`; kabar balik lewat satu metode,
//! `Core.onEvent(jenis, teks)`, yang bisa datang dari thread mana pun.
#![cfg(target_os = "android")]

mod log;

use anyhow::{Context, Result, anyhow};
use jni::objects::{GlobalRef, JObject, JString, JValue};
use jni::sys::{jboolean, jint};
use jni::{JNIEnv, JavaVM};
use ndk::native_window::NativeWindow;
use rf_app::store::{self, Prefs, Recent};
use rf_app::update::{self, Offer};
use rf_app::viewer::{self, Pass, Refused, SHOW_QUEUE, Shared, Show, Status, Target};
use rf_app::words::{FORGOTTEN, explain, pasted};
use rf_media::android::Player;
use rf_media::keys::typed;
use rf_net::{Missing, Node, Options, Peer, ServerCode};
use rf_proto::id;
use rf_proto::msg::{Button, Input};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot};
use tokio::task::AbortHandle;

/// Jenis kabar; angkanya sama dengan di `Core.kt`.
#[derive(Clone, Copy)]
enum Event { Peers = 0, Connecting = 1, Connected = 2, Live = 3, Lost = 4, Ended = 5, Broken = 6, Size = 7, Access = 8, Update = 9 }

struct App {
    rt: tokio::runtime::Runtime,
    vm: JavaVM,
    core: GlobalRef,
    /// Nama HP ini, ditampilkan di PC tujuan.
    me: String,
    node: Mutex<Option<Arc<Node>>>,
    lan: Mutex<Vec<Peer>>,
    /// Hanya daftar PC yang loginnya tersimpan yang dipakai di sini.
    prefs: Mutex<Prefs>,
    player: Player,
    session: Mutex<Option<Session>>,
    offer: Mutex<Option<Offer>>,
    /// Kode server diganti: jaringan dibuka ulang.
    restart: Notify,
}

/// Melepas `input` mengakhiri sesi dengan pamit. `text`: host mengenal `Input::Text`.
struct Session { input: UnboundedSender<Input>, task: AbortHandle, shared: Shared, live: Arc<AtomicBool>, text: Arc<AtomicBool> }

static APP: OnceLock<App> = OnceLock::new();

fn app() -> Result<&'static App> { APP.get().context("inti belum disiapkan") }

impl App {
    /// Kabar pembaruan: keadaannya, tab, lalu versi, persen, letak berkas, atau galatnya.
    fn tell_offer(&self) {
        let version = self.offer.lock().unwrap().as_ref().map(|o| o.version.clone());
        if let Some(v) = version { self.tell(Event::Update, &format!("ada\t{v}")); }
    }

    /// Satu PC per baris: tujuan, nama, dan `login` bila bisa masuk tanpa PIN.
    /// Yang loginnya tersimpan ikut tampil walau sedang tidak terlihat di WiFi.
    fn tell_peers(&self) {
        let (lan, prefs) = (self.lan.lock().unwrap(), self.prefs.lock().unwrap());
        // Nama datang dari PC lain dan tidak boleh merusak susunan barisnya.
        let name = |n: &str| n.replace(char::is_control, " ");
        let mut lines: Vec<String> = lan.iter().map(|p| format!("{}\t{}\t{}", p.addr.id, name(&p.name), if prefs.has_login(p.addr.id) { "login" } else { "" })).collect();
        lines.extend(prefs.recent.iter().filter(|r| r.key.is_some_and(|k| !lan.iter().any(|p| p.addr.id == k))).map(|r| format!("{}\t{}\tlogin", name(&r.target), name(&r.label))));
        drop((lan, prefs));
        self.tell(Event::Peers, &lines.join("\n"));
    }

    fn edit_prefs(&self, f: impl FnOnce(&mut Prefs)) {
        let mut p = self.prefs.lock().unwrap();
        f(&mut p);
        if let Err(e) = p.save() { tracing::warn!("menyimpan login: {e:#}"); }
        drop(p);
        self.tell_peers();
    }

    fn tell(&self, e: Event, text: &str) {
        let r = (|| -> Result<()> {
            let mut env = self.vm.attach_current_thread_permanently()?;
            // Thread Rust tidak pernah kembali ke Java, jadi rujukannya dilepas di sini.
            env.with_local_frame(4, |env| -> Result<()> {
                let text = env.new_string(text)?;
                env.call_method(&self.core, "onEvent", "(ILjava/lang/String;)V", &[JValue::Int(e as jint), JValue::Object(&text)])?;
                Ok(())
            })
        })();
        if let Err(e) = r { tracing::error!("mengabari antarmuka: {e:#}"); }
    }
}

// ---------------------------------------------------------------- dari Kotlin

/// Galat dan panik tidak boleh menyeberang ke Java.
fn guard(what: &str, f: impl FnOnce() -> Result<()>) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::error!("{what}: {e:#}"),
        Err(_) => tracing::error!("{what}: panik"),
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_start(mut env: JNIEnv, core: JObject, context: JObject, dir: JString, name: JString) {
    log::init();
    guard("menyiapkan inti", || {
        // Halaman utama dibuka lagi: prosesnya masih hidup, tapi daftarnya kosong.
        if let Some(app) = APP.get() { app.tell_peers(); app.tell_offer(); return Ok(()); }
        let (dir, me): (String, String) = (env.get_string(&dir)?.into(), env.get_string(&name)?.into());
        let _ = store::DATA_DIR.set(dir.into());
        let vm = env.get_java_vm()?;
        // Sengaja tidak pernah dilepas: dipakai selama proses hidup.
        let context = std::mem::ManuallyDrop::new(env.new_global_ref(context)?);
        // SAFETY: keduanya berlaku sampai proses berakhir, dan ini hanya sekali.
        unsafe { rf_net::install_android_jni_context(vm.get_java_vm_pointer().cast(), context.as_obj().as_raw().cast()); }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
        let core = env.new_global_ref(core)?;
        let app = App { rt, vm, core, me, node: Mutex::default(), lan: Mutex::default(), prefs: Mutex::new(Prefs::load()), player: Player::default(), session: Mutex::default(), offer: Mutex::default(), restart: Notify::new() };
        ensure_first(APP.set(app))?;
        let app = self::app()?;
        app.rt.spawn(network(app));
        app.rt.spawn(async move {
            let o = update::wait_for_new().await;
            *app.offer.lock().unwrap() = Some(o);
            app.tell_offer();
        });
        Ok(())
    });
}

fn ensure_first(r: Result<(), App>) -> Result<()> { r.map_err(|_| anyhow!("inti disiapkan dua kali")) }

#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_connect(mut env: JNIEnv, _: JObject, to: JString, pin: JString, way: jint) {
    guard("menyambung", || {
        let app = app()?;
        let (to, pin): (String, String) = (env.get_string(&to)?.into(), env.get_string(&pin)?.into());
        // Kiriman "Salin ID dan PIN" dari PC boleh ditempel utuh.
        let (to, with) = pasted(&to);
        let pin = with.unwrap_or_else(|| pin.chars().filter(char::is_ascii_digit).collect());
        // Urutannya sama dengan `Way` di `Core.kt`.
        let pass = match way { 2 => Pass::Ask, 3 => Pass::Saved, w => Pass::Pin { pin, save: w == 1 } };
        let mut slot = app.session.lock().unwrap();
        if let Some(old) = slot.take() { old.task.abort(); }
        let (input, keys) = unbounded_channel();
        let (shared, live, text) = (Shared::default(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (s, l, t) = (shared.clone(), live.clone(), text.clone());
        let task = app.rt.spawn(async move {
            app.tell(Event::Connecting, if matches!(pass, Pass::Ask) { "izin" } else { "" });
            let r = session(app, &to, pass, s, l, t, keys).await;
            tracing::info!("sesi berakhir: {}", r.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default());
            let why = r.err().map(|e| explain(&e)).unwrap_or_default();
            app.tell(Event::Ended, &why);
        }).abort_handle();
        *slot = Some(Session { input, task, shared, live, text });
        Ok(())
    });
}

/// Melupakan login di HP ini. `to`: isian pertama di baris daftar PC.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_forget(mut env: JNIEnv, _: JObject, to: JString) {
    guard("melupakan login", || {
        let to: String = env.get_string(&to)?.into();
        app()?.edit_prefs(|p| p.recent.retain(|r| r.target != to && r.key.is_none_or(|k| k.to_string() != to)));
        Ok(())
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_disconnect(_: JNIEnv, _: JObject) {
    guard("memutus", || {
        // Sesi yang sudah jalan pamit sendiri; yang belum tersambung dibatalkan.
        if let Some(s) = app()?.session.lock().unwrap().take() { if !s.live.load(Relaxed) { s.task.abort(); } }
        Ok(())
    });
}

/// Kode server yang diisi pengguna; kosong bila memakai yang bawaan.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_serverCode<'a>(env: JNIEnv<'a>, _: JObject) -> JString<'a> {
    let own = store::server_code().ok().flatten().filter(|c| store::built_in().as_ref() != Some(c));
    env.new_string(own.map(|c| c.to_string()).unwrap_or_default()).unwrap_or_default()
}

/// `false` bila kodenya tidak lengkap. Kosong berarti kembali ke bawaan.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_setServerCode(mut env: JNIEnv, _: JObject, code: JString) -> jboolean {
    let mut ok = false;
    guard("menyimpan kode server", || {
        let code: String = env.get_string(&code)?.into();
        let code = match code.trim() { "" => None, c => match c.parse::<ServerCode>() { Ok(c) => Some(c), Err(_) => return Ok(()) } };
        store::save_server_code(code.as_ref())?;
        app()?.restart.notify_one();
        ok = true;
        Ok(())
    });
    ok as jboolean
}

/// Mengunduh versi yang ditawarkan; memasangnya urusan Kotlin.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_download(_: JNIEnv, _: JObject) {
    guard("mengunduh pembaruan", || {
        let app = app()?;
        let o = app.offer.lock().unwrap().clone().context("tidak ada versi baru")?;
        app.rt.spawn(async move {
            match update::download(&o, |p| app.tell(Event::Update, &format!("unduh\t{p}"))).await {
                Ok(f) => app.tell(Event::Update, &format!("siap\t{}", f.display())),
                Err(e) => { tracing::warn!("mengunduh pembaruan: {e:#}"); app.tell(Event::Update, "gagal\tUnduhan gagal. Periksa koneksi internet, lalu coba lagi."); }
            }
        });
        Ok(())
    });
}

/// `surface` null berarti layar sesi akan dihancurkan.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_surface(env: JNIEnv, _: JObject, surface: JObject) {
    guard("layar sesi", || {
        let app = app()?;
        // SAFETY: `surface` rujukan sah selama pemanggilan ini; hasilnya memegang
        // rujukannya sendiri.
        let window = if surface.is_null() { None } else { Some(unsafe { NativeWindow::from_surface(env.get_native_interface().cast(), surface.as_raw().cast()) }.context("layar tidak sah")?) };
        let ready = window.is_some();
        app.player.set_window(window);
        // Layar PC yang diam tidak mengirim apa-apa, jadi keyframe harus diminta.
        if let Some(s) = app.session.lock().unwrap().as_ref().filter(|_| ready) { s.shared.need_key.store(true, Relaxed); }
        Ok(())
    });
}

/// Mengirim input ke PC tujuan; dibuang bila tidak ada sesi.
fn send(input: impl IntoIterator<Item = Input>) {
    guard("mengirim input", || {
        if let Some(s) = app()?.session.lock().unwrap().as_ref() { for i in input { let _ = s.input.send(i); } }
        Ok(())
    });
}

/// Posisi 0..=65535 di layar PC tujuan.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_move(_: JNIEnv, _: JObject, x: jint, y: jint) {
    let at = |v: jint| v.clamp(0, 65535) as u16;
    send([Input::MouseMove { x: at(x), y: at(y) }]);
}

#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_button(_: JNIEnv, _: JObject, right: jboolean, down: jboolean) {
    send([Input::MouseButton { button: if right != 0 { Button::Right } else { Button::Left }, down: down != 0 }]);
}

/// Dalam satuan roda Windows, 120 per takik.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_wheel(_: JNIEnv, _: JObject, dx: jint, dy: jint) {
    let turn = |v: jint| v.clamp(-32000, 32000) as i16;
    send([Input::Wheel { dx: turn(dx), dy: turn(dy) }]);
}

#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_key(_: JNIEnv, _: JObject, scancode: jint, extended: jboolean, down: jboolean) {
    send([Input::Key { scancode: scancode as u16, extended: extended != 0, down: down != 0 }]);
}

/// Mengetik. `held`: Ctrl, Alt, atau sejenisnya sedang ditahan. `false` bila ada
/// huruf yang tidak bisa diketik di FalDesk versi lama.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_type(mut env: JNIEnv, _: JObject, text: JString, held: jboolean) -> jboolean {
    let mut all = true;
    guard("mengetik", || {
        let text: String = env.get_string(&text)?.into();
        let known = app()?.session.lock().unwrap().as_ref().is_some_and(|s| s.text.load(Relaxed));
        for c in text.chars() {
            let keys = typed(c, held != 0, known);
            all &= !keys.is_empty();
            send(keys);
        }
        Ok(())
    });
    all as jboolean
}

#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_releaseAll(_: JNIEnv, _: JObject) { send([Input::ReleaseAll]); }

// ---------------------------------------------------------------- latar belakang

/// Menjaga jaringan tetap terbuka dan melaporkan PC yang terlihat di WiFi.
async fn network(app: &'static App) {
    loop {
        let r = async {
            let server = store::server_code()?;
            let node = Node::start(Options { secret: store::identity("viewer")?, host_name: None, mdns: true, bind: None, server, web: None }).await?;
            tracing::info!("jaringan siap: {:?}", node.endpoint.bound_sockets());
            Ok::<_, anyhow::Error>(Arc::new(node))
        }.await;
        match r {
            Ok(node) => {
                *app.node.lock().unwrap() = Some(node.clone());
                tokio::select! {
                    _ = node.watch_lan(|l| { *app.lan.lock().unwrap() = l; app.tell_peers(); }) => {}
                    _ = app.restart.notified() => {}
                }
                app.node.lock().unwrap().take();
                let _ = tokio::time::timeout(Duration::from_millis(1500), node.endpoint.close()).await;
            }
            Err(e) => {
                tracing::error!("jaringan: {e:#}");
                app.tell(Event::Broken, &format!("{e:#}"));
                let _ = tokio::time::timeout(Duration::from_secs(5), app.restart.notified()).await;
            }
        }
    }
}

/// Tujuan: kunci dari daftar LAN, ID 9 angka, atau nama PC.
async fn find(app: &App, node: &Node, to: &str) -> Result<Peer> {
    let to = to.trim();
    let near = app.lan.lock().unwrap().iter().find(|p| p.addr.id.to_string() == to || p.name.eq_ignore_ascii_case(to)).cloned();
    if let Some(p) = near { return Ok(p); }
    if let Some(n) = id::parse(to) { return node.find(n).await; }
    // Emulator tidak bisa melihat mDNS, jadi di build pengembangan boleh `kunci@ip:port`.
    #[cfg(debug_assertions)]
    if let Some((key, at)) = to.split_once('@') { return Ok(Peer { name: to.into(), id: None, addr: rf_net::EndpointAddr::new(key.parse()?).with_ip_addr(at.parse()?) }); }
    Err(Missing::NotHere.into())
}

async fn session(app: &'static App, to: &str, pass: Pass, shared: Shared, live: Arc<AtomicBool>, knows_text: Arc<AtomicBool>, keys: tokio::sync::mpsc::UnboundedReceiver<Input>) -> Result<()> {
    let node = app.node.lock().unwrap().clone().ok_or_else(|| Refused("Jaringan belum siap. Coba lagi sebentar.".into()))?;
    if matches!(&pass, Pass::Pin { pin, .. } if pin.is_empty()) { return Err(Refused("Masukkan PIN yang tampil di PC tujuan.".into()).into()); }
    let peer = find(app, &node, to).await?;
    let (key, keep_login, by_login) = (peer.addr.id, !matches!(pass, Pass::Pin { save: false, .. }), matches!(pass, Pass::Saved));
    if by_login && !app.prefs.lock().unwrap().has_login(key) { return Err(Refused(FORGOTTEN.into()).into()); }
    let recent = Recent { target: peer.id.map_or_else(|| peer.name.clone(), id::show), label: peer.name, key: Some(key) };
    let target = Target { addr: peer.addr, pass, me: app.me.clone() };
    let (show, frames) = mpsc::sync_channel(SHOW_QUEUE);
    let s = shared.clone();
    std::thread::Builder::new().name("tampil".into()).spawn(move || paint(app, frames, &s))?;

    // Gagal sebelum pernah tersambung langsung dikabarkan, tidak diulang.
    let (fail, failed) = oneshot::channel();
    let fail = Mutex::new(Some(fail));
    let status = |st: Status| match st {
        Status::Connecting => {}
        Status::Connected { saved, .. } => {
            if saved && keep_login && !live.swap(true, Relaxed) { app.edit_prefs(|p| p.remember(recent.clone())); }
            live.store(true, Relaxed);
            app.tell(Event::Connected, "");
        }
        Status::Access { input, text, .. } => { knows_text.store(text, Relaxed); app.tell(Event::Access, if input { "kendali" } else { "lihat" }); }
        Status::Live { rtt, route } => app.tell(Event::Live, &format!("{route}  {} ms", rtt.as_millis().max(1))),
        Status::Lost(e) => {
            tracing::warn!("koneksi terputus: {e}");
            if live.load(Relaxed) { app.tell(Event::Lost, &e); } else if let Some(f) = fail.lock().unwrap().take() { let _ = f.send(e); }
        }
    };
    let r = tokio::select! {
        r = viewer::run(&node, &target, show, shared, keys, status) => r,
        Ok(e) = failed => Err(anyhow!(e)),
    };
    // Dihapus di PC tujuan: lain kali langsung minta PIN.
    if by_login && r.as_ref().is_err_and(|e| e.downcast_ref::<Refused>().is_some_and(|r| r.0 == FORGOTTEN)) { app.edit_prefs(|p| p.forget_login(key)); }
    r
}

/// Berjalan sampai jaringan berhenti mengirim.
fn paint(app: &App, frames: mpsc::Receiver<Show>, shared: &Shared) {
    let player = &app.player;
    let (mut need_key, mut waiting) = (true, false);
    let (mut since, mut before) = (Instant::now(), player.shown());
    loop {
        // Gambar terakhir sebelum layar diam juga harus keluar, tanpa menunggu frame berikutnya.
        let next = if waiting { frames.recv_timeout(Duration::from_millis(2)) } else { frames.recv().map_err(Into::into) };
        let r = match next {
            Ok(Show::Size(w, h)) => { player.set_size(w, h); app.tell(Event::Size, &format!("{w}x{h}")); need_key = true; Ok(()) }
            Ok(Show::Frame(f)) if need_key && !f.key => Ok(()),
            Ok(Show::Frame(f)) => { need_key = false; player.show(&f.data, f.ts_us) }
            Err(RecvTimeoutError::Timeout) => Ok(()),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match r.and_then(|_| player.drain()) {
            Ok(w) => waiting = w,
            Err(e) => {
                tracing::warn!("minta keyframe: {e:#}");
                (need_key, waiting) = (true, false);
                shared.need_key.store(true, Relaxed);
            }
        }
        if since.elapsed() >= Duration::from_secs(2) {
            let now = player.shown();
            tracing::debug!("{:.0} gambar per detik, total {now}", (now - before) as f64 / since.elapsed().as_secs_f64());
            (since, before) = (Instant::now(), now);
        }
    }
}
