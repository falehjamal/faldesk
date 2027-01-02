//! Jembatan antara aplikasi Kotlin (`android/`) dan inti FalDesk.
//!
//! Kotlin memanggil fungsi `Java_..._Core_*`; kabar balik lewat satu metode,
//! `Core.onEvent(jenis, teks)`, yang bisa datang dari thread mana pun.
#![cfg(target_os = "android")]

mod log;

use anyhow::{Context, Result, anyhow};
use jni::objects::{GlobalRef, JByteArray, JIntArray, JObject, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jint};
use jni::{JNIEnv, JavaVM};
use ndk::native_window::NativeWindow;
use rf_app::clip::{self, Board, Content};
use rf_app::files::{self, Knobs, News};
use rf_app::store::{self, Prefs, Recent};
use rf_app::update::{self, Offer};
use rf_app::viewer::{self, Pass, Refused, SHOW_QUEUE, Shared, Show, Status, Target};
use rf_app::wake;
use rf_app::words::{FORGOTTEN, explain, pasted};
use rf_media::android::Player;
use rf_media::bar::{Act, Lane, Moves, Wish, summary};
use rf_media::keys::typed;
use rf_net::{AbortOnDrop, Missing, Node, Options, Peer, ServerCode, knock};
use rf_proto::files::Kind;
use rf_proto::id;
use rf_proto::msg::{Button, Input};
use std::fs::File;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot, watch};
use tokio::task::AbortHandle;

/// Jenis kabar; angkanya sama dengan di `Core.kt`.
#[derive(Clone, Copy)]
enum Event { Peers = 0, Connecting = 1, Connected = 2, Live = 3, Lost = 4, Ended = 5, Broken = 6, Size = 7, Access = 8, Update = 9, Files = 10, Clip = 11 }

/// Gambar yang disalin di PC, di folder data; sama dengan `ApkProvider.PICTURE`.
const PICTURE: &str = "salinan.png";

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
    /// Kabar terakhir kedua jalur transfer.
    moves: Mutex<Moves>,
    /// FalDesk sedang di depan.
    front: watch::Sender<bool>,
    /// Kode server diganti: jaringan dibuka ulang.
    restart: Notify,
}

/// Melepas `input` mengakhiri sesi dengan pamit. `text`: host mengenal `Input::Text`.
/// `wish` dan `knobs`: transfer file.
struct Session { input: UnboundedSender<Input>, wish: UnboundedSender<Wish>, knobs: Arc<Knobs>, task: AbortHandle, shared: Shared, live: Arc<AtomicBool>, text: Arc<AtomicBool> }

static APP: OnceLock<App> = OnceLock::new();

fn app() -> Result<&'static App> { APP.get().context("inti belum disiapkan") }

impl App {
    /// Kabar pembaruan: keadaannya, tab, lalu versi, persen, letak berkas, atau galatnya.
    fn tell_offer(&self) {
        let version = self.offer.lock().unwrap().as_ref().map(|o| o.version.clone());
        if let Some(v) = version { self.tell(Event::Update, &format!("ada\t{v}")); }
    }

    fn offered(&self, o: Offer) { *self.offer.lock().unwrap() = Some(o); self.tell_offer(); }

    /// Kabar transfer file, dipisah tab: keadaan jalur kirim, keadaan jalur ambil,
    /// persennya (atau -1), lalu kalimatnya. Keadaan: `tawaran` menunggu jawaban,
    /// `jalan` bisa dibatalkan, `selesai`, `gagal`, atau kosong.
    fn tell_files(&self, l: Lane, n: News) {
        let mut all = self.moves.lock().unwrap();
        all[l as usize] = n.shown();
        let state = all.each_ref().map(|m| m.as_ref().map_or("", |m| match m.acts { [Act::Accept, ..] => "tawaran", [Act::Stop] => "jalan", [Act::Show] => "selesai", _ => "gagal" }));
        let parts: Vec<f32> = all.iter().flatten().filter_map(|m| m.part).collect();
        let percent = if parts.is_empty() { -1 } else { (parts.iter().sum::<f32>() / parts.len() as f32 * 100.0) as i32 };
        let text = format!("{}\t{}\t{percent}\t{}", state[0], state[1], summary(&all));
        drop(all);
        self.tell(Event::Files, &text);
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
extern "system" fn Java_id_faleh_faldesk_Core_start(mut env: JNIEnv, core: JObject, context: JObject, dir: JString, downloads: JString, name: JString) {
    log::init();
    guard("menyiapkan inti", || {
        // Halaman utama dibuka lagi: prosesnya masih hidup, tapi daftarnya kosong.
        if let Some(app) = APP.get() { app.tell_peers(); app.tell_offer(); return Ok(()); }
        let (dir, downloads, me): (String, String, String) = (env.get_string(&dir)?.into(), env.get_string(&downloads)?.into(), env.get_string(&name)?.into());
        let _ = (store::DATA_DIR.set(dir.into()), store::DOWNLOADS.set(downloads.into()));
        let vm = env.get_java_vm()?;
        // Sengaja tidak pernah dilepas: dipakai selama proses hidup.
        let context = std::mem::ManuallyDrop::new(env.new_global_ref(context)?);
        // SAFETY: keduanya berlaku sampai proses berakhir, dan ini hanya sekali.
        unsafe { rf_net::install_android_jni_context(vm.get_java_vm_pointer().cast(), context.as_obj().as_raw().cast()); }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
        let core = env.new_global_ref(core)?;
        let app = App { rt, vm, core, me, node: Mutex::default(), lan: Mutex::default(), prefs: Mutex::new(Prefs::load()), player: Player::default(), session: Mutex::default(), offer: Mutex::default(), moves: Mutex::default(), front: watch::Sender::new(true), restart: Notify::new() };
        ensure_first(APP.set(app))?;
        let app = self::app()?;
        app.rt.spawn(network(app));
        app.rt.spawn(async move {
            update::watch(|o| if app.offer.lock().unwrap().as_ref() != Some(&o) { app.offered(o); }).await;
        });
        Ok(())
    });
}

/// Clipboard HP. Dari sini hanya bisa diisi: Android hanya mengizinkan membacanya
/// atas permintaan orangnya, lewat `Core_paste`.
struct Phone(&'static App);
impl Board for Phone {
    fn count(&self) -> u64 { 0 }
    fn read(&self) -> Result<Option<Content>> { Ok(None) }
    fn put(&self, c: &Content) -> Result<()> {
        match c.kind {
            Kind::Text => self.0.tell(Event::Clip, &format!("teks\t{}", std::str::from_utf8(&c.data).context("teks rusak")?)),
            Kind::Image => {
                // Diganti sekaligus, supaya yang sedang menempel gambar sebelumnya tidak membaca separuhnya.
                let (to, part) = (store::data_dir()?.join(PICTURE), store::data_dir()?.join("salinan.tmp"));
                std::fs::write(&part, &c.data)?;
                std::fs::rename(part, to)?;
                self.0.tell(Event::Clip, "gambar\t");
            }
        }
        Ok(())
    }
}

fn ensure_first(r: Result<(), App>) -> Result<()> { r.map_err(|_| anyhow!("inti disiapkan dua kali")) }

#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_connect(mut env: JNIEnv, _: JObject, to: JString, pin: JString, way: jint) {
    guard("menyambung", || {
        let app = app()?;
        let (to, pin): (String, String) = (env.get_string(&to)?.into(), env.get_string(&pin)?.into());
        // Kiriman "Salin ID dan PIN" dari PC boleh ditempel utuh.
        let (to, with) = pasted(&to);
        let pasted_pin = with.is_some();
        let digits = || with.unwrap_or_else(|| pin.chars().filter(char::is_ascii_digit).collect());
        // Urutannya sama dengan `Way` di `Core.kt`.
        let pass = match way { 2 => Pass::Ask, 3 => Pass::Saved, w @ (4 | 5) if !pasted_pin => Pass::Password { password: pin.trim().into(), save: w == 5 }, w => Pass::Pin { save: w == 1 || w == 5, pin: digits() } };
        let mut slot = app.session.lock().unwrap();
        if let Some(old) = slot.take() { old.task.abort(); }
        let ((input, keys), (wish, wishes), knobs) = (unbounded_channel(), unbounded_channel(), Arc::<Knobs>::default());
        let (shared, live, text) = (Shared::default(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (s, l, t, k) = (shared.clone(), live.clone(), text.clone(), knobs.clone());
        let task = app.rt.spawn(async move {
            app.tell(Event::Connecting, if matches!(pass, Pass::Ask) { "izin" } else { "" });
            // Kiriman yang belum selesai ikut berhenti bersama sesinya.
            let files = store::downloads().map(|dir| AbortOnDrop(tokio::spawn(files::run(s.link.subscribe(), wishes, k, dir, |l, n| app.tell_files(l, n)))));
            let copies = AbortOnDrop(tokio::spawn(clip::run(s.link.subscribe(), app.front.subscribe(), Arc::new(Phone(app)))));
            let r = session_awake(app, &to, pass, s, l, t, keys).await;
            drop((files, copies));
            for l in [Lane::Send, Lane::Get] { app.tell_files(l, News::Idle); }
            tracing::info!("sesi berakhir: {}", r.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default());
            let why = r.err().map(|e| explain(&e)).unwrap_or_default();
            app.tell(Event::Ended, &why);
        }).abort_handle();
        *slot = Some(Session { input, wish, knobs, task, shared, live, text });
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

/// Memeriksa versi baru sekarang juga. Jawabannya selalu datang: `ada`, `terbaru`, atau `gagalcek`.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_checkUpdate(_: JNIEnv, _: JObject) {
    guard("memeriksa versi baru", || {
        let app = app()?;
        app.rt.spawn(async move {
            match update::check().await {
                Ok(Some(o)) => app.offered(o),
                Ok(None) => app.tell(Event::Update, "terbaru\t"),
                Err(e) => { tracing::warn!("memeriksa versi baru: {e:#}"); app.tell(Event::Update, "gagalcek\t"); }
            }
        });
        Ok(())
    });
}

/// Mengunduh versi yang ditawarkan; memasangnya urusan Kotlin.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_download(_: JNIEnv, _: JObject) {
    guard("mengunduh pembaruan", || {
        let app = app()?;
        let o = app.offer.lock().unwrap().clone().context("tidak ada versi baru")?;
        app.rt.spawn(async move {
            let o = update::newest(o).await;
            *app.offer.lock().unwrap() = Some(o.clone());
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

fn with_session(what: &str, f: impl FnOnce(&Session)) {
    guard(what, || { if let Some(s) = app()?.session.lock().unwrap().as_ref() { f(s); } Ok(()) });
}

/// Mengirim file yang sudah dibuka Kotlin. `fds` sejak ini milik sisi Rust.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_sendFiles(mut env: JNIEnv, _: JObject, names: JObjectArray, fds: JIntArray) {
    guard("mengirim file", || {
        let mut raw = vec![0; env.get_array_length(&fds)? as usize];
        env.get_int_array_region(&fds, 0, &mut raw)?;
        // SAFETY: Kotlin melepasnya dengan `detachFd`, jadi tiap nomor hanya dimiliki di sini.
        let open: Vec<File> = raw.into_iter().map(|fd| unsafe { OwnedFd::from_raw_fd(fd) }.into()).collect();
        let files = open.into_iter().enumerate().map(|(n, f)| -> Result<_> {
            let name = JString::from(env.get_object_array_element(&names, n as jint)?);
            let text = env.get_string(&name)?.into();
            env.delete_local_ref(name)?;
            Ok((text, Arc::new(f)))
        }).collect::<Result<Vec<_>>>()?;
        with_session("mengirim file", |s| { let _ = s.wish.send(Wish::Give(files)); });
        Ok(())
    });
}

/// Mengambil file atau folder; dipilih di layar PC tujuan.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_fetchFiles(_: JNIEnv, _: JObject, folder: jboolean) { with_session("mengambil file", |s| { let _ = s.wish.send(Wish::Fetch { folder: folder != 0 }); }); }

/// Menunjukkan kiriman terakhir di layar PC tujuan.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_revealFiles(_: JNIEnv, _: JObject) { with_session("menunjukkan file", |s| { let _ = s.wish.send(Wish::Reveal); }); }

/// Membatalkan yang sedang dikirim atau diambil, atau menolak yang ditawarkan.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_stopFiles(_: JNIEnv, _: JObject, sending: jboolean) { with_session("membatalkan transfer", |s| s.knobs.turn(if sending != 0 { Lane::Send } else { Lane::Get }, Act::Stop)); }

/// Menerima yang ditawarkan orang di PC tujuan.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_acceptFiles(_: JNIEnv, _: JObject) { with_session("menerima file", |s| s.knobs.turn(Lane::Get, Act::Accept)); }

/// Mendahulukan transfer file daripada layar, atau tidak lagi.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_rush(_: JNIEnv, _: JObject, on: jboolean) { with_session("mendahulukan file", |s| s.shared.rush.store(on != 0, Relaxed)); }

/// Menghitamkan monitor PC tujuan, atau menampilkannya lagi.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_darken(_: JNIEnv, _: JObject, on: jboolean) { send([Input::Dark(on != 0)]); }

/// Menaruh salinan HP di clipboard PC tujuan, lalu menekan Ctrl+V di sana.
#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_paste(env: JNIEnv, _: JObject, image: jboolean, data: JByteArray) {
    guard("menempel", || {
        let c = Content { kind: if image != 0 { Kind::Image } else { Kind::Text }, data: env.convert_byte_array(&data)? };
        let app = app()?;
        with_session("menempel", |s| {
            // Tidak ikut memegang `input`, supaya sesinya tetap bisa berakhir di tengah kiriman.
            let (line, input) = (s.shared.link.borrow().clone(), s.input.downgrade());
            app.rt.spawn(async move {
                let r = match &line { Some(l) => clip::give(l, &c).await, None => Err(anyhow!("belum tersambung")) };
                if let Err(e) = r {
                    tracing::warn!("menempel: {e:#}");
                    return app.tell(Event::Clip, &format!("gagal\tTidak bisa menempel: {e:#}."));
                }
                // Baru sekarang, setelah clipboard di sana benar-benar berisi.
                let ctrl = |down| Input::Key { scancode: 0x1D, extended: false, down };
                if let Some(to) = input.upgrade() { for i in [ctrl(true)].into_iter().chain(typed('v', true, true)).chain([ctrl(false)]) { let _ = to.send(i); } }
            });
        });
        Ok(())
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_id_faleh_faldesk_Core_front(_: JNIEnv, _: JObject, on: jboolean) { guard("latar belakang", || { app()?.front.send_replace(on != 0); Ok(()) }); }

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

/// Tujuan: kunci dari daftar LAN, alamat IP, ID 9 angka, atau nama PC.
async fn find(app: &App, node: &Node, to: &str) -> Result<Peer> {
    let to = to.trim();
    let near = app.lan.lock().unwrap().iter().find(|p| p.addr.id.to_string() == to || p.name.eq_ignore_ascii_case(to)).cloned();
    if let Some(p) = near { return Ok(p); }
    // Alamat IP lebih dulu, karena 192.168.1.10 juga berisi sembilan angka.
    if let Some(ip) = knock::parse(to) { return node.find_at(ip).await; }
    if let Some(n) = id::parse(to) { return node.find(n).await; }
    // Emulator tidak bisa melihat mDNS, jadi di build pengembangan boleh `kunci@ip:port`.
    #[cfg(debug_assertions)]
    if let Some((key, at)) = to.split_once('@') { return Ok(Peer { name: to.into(), id: None, addr: rf_net::EndpointAddr::new(key.parse()?).with_ip_addr(at.parse()?) }); }
    Err(Missing::NotHere.into())
}

type Keys = Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Input>>>;

/// Seperti `session`, dan membangunkan PC tujuan yang tidak menjawab.
async fn session_awake(app: &'static App, to: &str, pass: Pass, shared: Shared, live: Arc<AtomicBool>, knows_text: Arc<AtomicBool>, keys: tokio::sync::mpsc::UnboundedReceiver<Input>) -> Result<()> {
    let keys = Arc::new(tokio::sync::Mutex::new(keys));
    let join = || session(app, to, pass.clone(), shared.clone(), live.clone(), knows_text.clone(), keys.clone());
    let Err(e) = join().await else { return Ok(()) };
    let prefs = app.prefs.lock().unwrap().clone();
    let macs = prefs.macs_of(to, to.parse().ok());
    let node = app.node.lock().unwrap().clone().filter(|_| wake::worth_it(&e) && !macs.is_empty());
    let Some(node) = node else { return Err(e) };
    app.tell(Event::Connecting, "bangun");
    wake::until_awake(node, &prefs, macs, join).await
}

async fn session(app: &'static App, to: &str, pass: Pass, shared: Shared, live: Arc<AtomicBool>, knows_text: Arc<AtomicBool>, keys: Keys) -> Result<()> {
    let node = app.node.lock().unwrap().clone().ok_or_else(|| Refused("Jaringan belum siap. Coba lagi sebentar.".into()))?;
    if matches!(&pass, Pass::Pin { pin, .. } if pin.is_empty()) { return Err(Refused("Masukkan PIN yang tampil di PC tujuan.".into()).into()); }
    if matches!(&pass, Pass::Password { password, .. } if password.is_empty()) { return Err(Refused("Masukkan password permanen PC tujuan.".into()).into()); }
    let peer = find(app, &node, to).await?;
    let (key, keep_login, by_login) = (peer.addr.id, pass.keeps(), matches!(pass, Pass::Saved));
    if by_login && !app.prefs.lock().unwrap().has_login(key) { return Err(Refused(FORGOTTEN.into()).into()); }
    let at = knock::parse(to).map(|ip| ip.to_string());
    let recent = Recent { target: at.or(peer.id.map(id::show)).unwrap_or_else(|| peer.name.clone()), label: peer.name, key: Some(key), macs: vec![] };
    let target = Target { addr: peer.addr, pass, me: app.me.clone() };
    let (show, frames) = mpsc::sync_channel(SHOW_QUEUE);
    let (s, rushing) = (shared.clone(), shared.rush.clone());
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
        Status::Access { input, text, files, clip, dark, macs, rush } => {
            app.edit_prefs(|p| { p.keep_macs(&recent.target, &macs); });
            knows_text.store(text, Relaxed);
            let rushing = rushing.load(Relaxed);
            let can: Vec<&str> = [("kendali", true), ("file", files), ("clip", clip), ("terang", dark == Some(false)), ("gelap", dark == Some(true)), ("biasa", rush && !rushing), ("utama", rush && rushing)].into_iter().filter(|c| input && c.1).map(|c| c.0).collect();
            app.tell(Event::Access, &can.join(" "));
        }
        Status::Live { rtt, route } => app.tell(Event::Live, &format!("{route}  {} ms", rtt.as_millis().max(1))),
        Status::Lost(e) => {
            tracing::warn!("koneksi terputus: {e}");
            if live.load(Relaxed) { app.tell(Event::Lost, &e); } else if let Some(f) = fail.lock().unwrap().take() { let _ = f.send(e); }
        }
    };
    let mut keys = keys.lock().await;
    let r = tokio::select! {
        r = viewer::run(&node, &target, show, shared, &mut keys, status) => r,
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
