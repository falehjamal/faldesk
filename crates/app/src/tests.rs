use crate::control::{Control, Source};
use crate::host;
use crate::viewer::{self, Refused, Shared, Show, Status, Target};
use rf_media::input::{Injector, cursor, is_down};
use rf_net::emulate::{HOST_BIND, VIEWER_BIND, free_port};
use rf_net::{EndpointAddr, Node, Options, Route, SecretKey, ServerCode, emulate::{Link, Spec}};
use rf_proto::msg::Input;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;

/// Kode virtual dan scancode tombol yang tidak dipakai program lain.
const F24: (u16, u16) = (0x87, 0x76);

struct Rig { frames: mpsc::Receiver<Show>, input: UnboundedSender<Input>, client: JoinHandle<anyhow::Result<()>>, status: mpsc::Receiver<Status>, control: Arc<Control>, link: Link, _host: JoinHandle<()> }

fn host_with(input: bool) -> Arc<Control> { Control::new("123456".into(), input, || {}) }

async fn rig(source: Source, control: Arc<Control>, viewer_pin: &str, server: Option<ServerCode>) -> Rig {
    let node = async |host: bool| {
        let bind = Some(if host { HOST_BIND } else { VIEWER_BIND }.parse().unwrap());
        Node::start(Options { secret: SecretKey::generate(), host_name: host.then(|| "uji".into()), mdns: false, bind, server: server.clone(), web: None }).await.unwrap()
    };
    let (h, v) = (node(true).await, node(false).await);
    let link = Link::start(h.endpoint.bound_sockets()[0], Spec::default()).unwrap();
    let mut addr = EndpointAddr::new(h.endpoint.id()).with_ip_addr(link.addr);
    if let Some(s) = &server { addr = addr.with_relay_url(s.relay_url().unwrap()); }
    let c = control.clone();
    let _host = tokio::spawn(async move { let _ = host::serve(&h, source, c).await; });
    let (show, frames) = mpsc::channel();
    let (input, rx) = unbounded_channel();
    let pin = viewer_pin.to_string();
    let (tell, status) = mpsc::channel();
    let client = tokio::spawn(async move { viewer::run(&v, &Target { addr, pin, me: "PC Penguji".into() }, show, Shared::default(), rx, move |s| { let _ = tell.send(s); }).await });
    Rig { frames, input, client, status, control, link, _host }
}

async fn until(what: &str, ok: impl Fn() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < Duration::from_secs(3), "tidak terjadi: {what}; kursor di {:?}", cursor());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_pin_sees_nothing() {
    let r = rig(Source::Synthetic(Duration::ZERO), host_with(true), "654321", None).await;
    let e = tokio::time::timeout(Duration::from_secs(10), r.client).await.unwrap().unwrap().unwrap_err();
    assert!(e.is::<Refused>(), "{e:#}");
    assert!(r.frames.try_iter().next().is_none(), "layar bocor sebelum PIN benar");
}

/// Izin input diganti di tengah sesi, lalu host mengakhiri sesi.
#[tokio::test(flavor = "multi_thread")]
async fn host_controls_a_running_session() {
    let r = rig(Source::Synthetic(Duration::ZERO), host_with(false), "123456", None).await;
    let Ok(Show::Size(..)) = r.frames.recv_timeout(Duration::from_secs(10)) else { panic!("sesi tidak dimulai") };
    let Ok(Show::Frame(_)) = r.frames.recv_timeout(Duration::from_secs(10)) else { panic!("gambar tidak sampai") };
    assert_eq!(r.control.guest().unwrap().name, "PC Penguji");
    let _tidy = ReleaseF24;
    let press = || r.input.send(Input::Key { scancode: F24.1, extended: false, down: true }).unwrap();
    press();
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(1) {
        assert!(!is_down(F24.0), "input dijalankan padahal hanya boleh melihat");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    r.control.set_input(true);
    press();
    until("input diizinkan", || is_down(F24.0)).await;
    r.control.set_input(false);
    until("tombol dilepas saat izin dicabut", || !is_down(F24.0)).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let told: Vec<_> = r.status.try_iter().filter_map(|s| match s { Status::Access { input, .. } => Some(input), _ => None }).collect();
    assert_eq!((told.first(), told.last()), (Some(&false), Some(&false)), "viewer tidak diberi tahu izinnya: {told:?}");

    r.control.kick();
    let e = tokio::time::timeout(Duration::from_secs(5), r.client).await.unwrap().unwrap().unwrap_err();
    assert!(e.is::<Refused>(), "viewer mencoba menyambung lagi: {e:#}");
    until("daftar tamu kosong", || r.control.guest().is_none()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_door_refuses_even_the_right_pin() {
    let control = host_with(true);
    control.set_open(false);
    let r = rig(Source::Synthetic(Duration::ZERO), control, "123456", None).await;
    let e = tokio::time::timeout(Duration::from_secs(10), r.client).await.unwrap().unwrap().unwrap_err();
    assert!(e.downcast_ref::<Refused>().is_some_and(|r| r.0.contains("tidak menerima")), "{e:#}");
    assert!(r.frames.try_iter().next().is_none());
}

/// Kiriman "Salin ID dan PIN" ditempel utuh ke kolom ID di PC lain.
#[test]
fn what_is_copied_here_can_be_pasted_there() {
    use crate::words::{pasted, to_share};
    let yes = Some("123456".to_string());
    // Kolom satu baris mengubah baris baru menjadi spasi.
    for text in [to_share(Some(123_045_006), "PC", "123 456"), to_share(Some(123_045_006), "PC", "123 456").replace('\n', " ")] { assert_eq!(pasted(&text), ("123 045 006".into(), yes.clone())); }
    assert_eq!(pasted(&to_share(None, "PC Kasir", "123 456")), ("PC Kasir".into(), yes));
    assert_eq!(pasted("ID: 123 045 006"), ("123 045 006".into(), None));
    assert_eq!(pasted(" PC-PIN:1 "), ("PC-PIN:1".into(), None), "nama PC biasa tidak boleh diubah");
}

/// Seluruh jalur yang dipakai jendela utama, sampai pesan yang dibaca orang.
#[tokio::test(flavor = "multi_thread")]
async fn core_explains_what_went_wrong() {
    use crate::core::{Core, Join, Net, To};
    let dir = std::env::temp_dir().join(format!("rf-inti-{}", SecretKey::generate().public().fmt_short()));
    unsafe { std::env::set_var("FALDESK_DATA", &dir) };
    let name = format!("UJI-{}", SecretKey::generate().public().fmt_short());
    let h = Node::start(Options { secret: SecretKey::generate(), host_name: Some(name.clone()), mdns: true, bind: None, server: None, web: None }).await.unwrap();
    tokio::spawn(async move { let _ = host::serve(&h, Source::Synthetic(Duration::ZERO), host_with(true)).await; });
    // PC yang hanya bisa dicapai lewat server, sama sekali tidak terlihat di LAN.
    let server = rf_server::Server::start(rf_server::Config { listen: "127.0.0.1".parse().unwrap(), port: free_port(), public: "127.0.0.1".into(), behind: None, data: dir.join("server") }).await.unwrap();
    let code = server.code.clone();
    let far = Node::start(Options { secret: SecretKey::generate(), host_name: Some("JAUH".into()), mdns: false, bind: Some(HOST_BIND.parse().unwrap()), server: Some(code.clone()), web: None }).await.unwrap();
    let (tell_id, far_id) = tokio::sync::oneshot::channel();
    tokio::spawn(async move { tokio::select! { _ = host::serve(&far, Source::Synthetic(Duration::ZERO), host_with(true)) => {}, _ = far.register(|id| { let _ = tell_id.send(id); }) => {} } });
    let far_id = tokio::time::timeout(Duration::from_secs(15), far_id).await.expect("PC jauh tidak terdaftar").unwrap();
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let core = Core::start(Source::Synthetic(Duration::ZERO), || {}).unwrap();
        let wait = |what: &str, ok: &dyn Fn() -> bool| { let t = Instant::now(); while !ok() { assert!(t.elapsed() < Duration::from_secs(20), "tidak terjadi: {what}"); std::thread::sleep(Duration::from_millis(20)); } };
        wait("host muncul di daftar LAN", &|| core.view().lan.iter().any(|p| p.name == name));
        let failed = |to: To, pin: &str| {
            core.connect(to, pin.into());
            wait("sambungan gagal", &|| matches!(core.view().join, Join::Failed(_)));
            match core.view().join { Join::Failed(m) => m, _ => unreachable!() }
        };
        assert_eq!(failed(To::Typed(name.to_lowercase()), "000000"), "PIN salah. Lihat lagi PIN di PC tujuan.");
        assert_eq!(failed(To::Typed("TIDAK-ADA".into()), "123456"), "Tidak ada PC dengan nama itu di jaringan ini.");
        assert!(failed(To::Typed("123 456 789".into()), "123456").contains("isi kode server"));
        assert!(core.apply("", "").is_err() && core.apply("PC", "rusak").is_err());
        core.apply("PC", &code.to_string()).unwrap();
        wait("PC ini online dan punya ID", &|| core.view().net == Net::Online && core.view().id.is_some());
        assert_eq!(failed(To::Typed(rf_proto::id::show(far_id)), "000000"), "PIN salah. Lihat lagi PIN di PC tujuan.");
        rt.block_on(server.stop());
        assert!(failed(To::Typed(rf_proto::id::show(far_id)), "000000").starts_with("Server internet tidak terjangkau."));
        wait("gangguan internet terlihat", &|| core.view().net == Net::Offline);
        assert!(core.view().lan.iter().any(|p| p.name == name), "LAN harus tetap jalan tanpa internet");
        assert!(core.view().prefs.recent.is_empty(), "yang gagal tidak boleh diingat");
    }).await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

/// PIN benar: jendela sesi terbuka, diingat, lalu diakhiri dari sisi host.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "membuka jendela"]
async fn core_opens_a_session_and_reports_how_it_ended() {
    use crate::core::{Core, Join, To};
    let dir = std::env::temp_dir().join(format!("rf-inti-{}", SecretKey::generate().public().fmt_short()));
    unsafe { std::env::set_var("FALDESK_DATA", &dir) };
    let (name, control) = (format!("UJI-{}", SecretKey::generate().public().fmt_short()), host_with(true));
    let h = Node::start(Options { secret: SecretKey::generate(), host_name: Some(name.clone()), mdns: true, bind: None, server: None, web: None }).await.unwrap();
    let c = control.clone();
    tokio::spawn(async move { let _ = host::serve(&h, Source::Synthetic(Duration::ZERO), c).await; });
    tokio::task::spawn_blocking(move || {
        let core = Core::start(Source::Synthetic(Duration::ZERO), || {}).unwrap();
        let wait = |what: &str, ok: &dyn Fn() -> bool| { let t = Instant::now(); while !ok() { assert!(t.elapsed() < Duration::from_secs(20), "tidak terjadi: {what}"); std::thread::sleep(Duration::from_millis(20)); } };
        wait("host muncul di daftar LAN", &|| core.view().lan.iter().any(|p| p.name == name));
        core.connect(To::Typed(name.clone()), "123456".into());
        assert_eq!(core.view().join, Join::Busy);
        wait("sesi terbuka", &|| core.view().join == Join::Idle && control.guest().is_some());
        assert_eq!(core.view().prefs.recent[0].target, name);
        assert_eq!(control.guest().unwrap().name, core.view().prefs.name);
        std::thread::sleep(Duration::from_secs(1));
        control.kick();
        wait("alasan berakhir tampil", &|| core.view().note.as_deref() == Some("Sesi diakhiri oleh PC tujuan."));
    }).await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

struct ReleaseF24;
impl Drop for ReleaseF24 {
    fn drop(&mut self) { Injector::new(rf_media::RECT::default()).apply(Input::Key { scancode: F24.1, extended: false, down: false }); }
}

/// LAN mati di tengah sesi: video harus lanjut lewat relay tanpa menyambung
/// ulang dan tanpa memasukkan PIN lagi.
#[tokio::test(flavor = "multi_thread")]
async fn video_moves_to_the_relay_when_lan_dies() {
    let dir = std::env::temp_dir().join(format!("rf-uji-{}", SecretKey::generate().public().fmt_short()));
    let port = free_port();
    let server = rf_server::Server::start(rf_server::Config { listen: [127, 0, 0, 1].into(), port, public: "127.0.0.1".into(), behind: None, data: dir.clone() }).await.unwrap();
    let r = rig(Source::Synthetic(Duration::from_secs(60)), host_with(true), "123456", Some(server.code.clone())).await;
    let route = |r: &Rig| r.status.try_iter().filter_map(|s| match s { Status::Live { route, .. } => Some(route), Status::Lost(e) => panic!("sesi terputus: {e}"), _ => None }).last();
    let frames = |r: &Rig| r.frames.try_iter().filter(|s| matches!(s, Show::Frame(_))).count();
    let t = Instant::now();
    while route(&r) != Some(Route::Lan) { assert!(t.elapsed() < Duration::from_secs(10), "tidak memakai LAN"); tokio::time::sleep(Duration::from_millis(250)).await; }
    tokio::time::sleep(Duration::from_secs(1)).await;
    // Ditunggu, bukan dihitung per detik: GPU dipakai beberapa tes sekaligus.
    let (t, mut seen) = (Instant::now(), 0);
    while seen <= 20 { seen += frames(&r); assert!(t.elapsed() < Duration::from_secs(10), "video hanya {seen} gambar"); tokio::time::sleep(Duration::from_millis(20)).await; }
    let _ = route(&r);

    r.link.down.store(true, Relaxed);
    let (cut, mut last, mut gap) = (Instant::now(), Instant::now(), Duration::ZERO);
    while cut.elapsed() < Duration::from_secs(8) {
        if frames(&r) > 0 { gap = gap.max(last.elapsed()); last = Instant::now(); }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let after: Vec<_> = r.status.try_iter().collect();
    assert!(!after.iter().any(|s| matches!(s, Status::Connecting | Status::Connected { .. } | Status::Lost(_))), "menyambung ulang, bukan pindah jalur");
    let now = after.iter().rev().find_map(|s| match s { Status::Live { route, .. } => Some(*route), _ => None });
    println!("LAN mati: gambar berhenti {gap:?}, lalu lanjut lewat {:?}", now);
    assert_eq!(now, Some(Route::Relay));
    assert!(last.elapsed() < Duration::from_millis(500), "video tidak lanjut");
    assert!(gap < Duration::from_secs(4), "jeda {gap:?}");
    server.stop().await;
    let _ = std::fs::remove_dir_all(dir);
}

/// Layar asli tampil, input asli sampai, dan tombol yang masih ditekan saat
/// viewer menghilang dilepas. Menggeser mouse sebentar lalu mengembalikannya.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "menggerakkan mouse sungguhan"]
async fn real_screen_and_input() {
    let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).with_ansi(false).try_init();
    rf_media::init_process();
    let home = cursor();
    let r = rig(Source::Screen(0), host_with(true), "123456", None).await;
    let Ok(Show::Size(w, h)) = r.frames.recv_timeout(Duration::from_secs(10)) else { panic!("ukuran layar tidak diterima") };
    let _tidy = Tidy { home, size: (w, h) };
    let Ok(Show::Frame(f)) = r.frames.recv_timeout(Duration::from_secs(10)) else { panic!("layar tidak diterima") };
    assert!(f.key && f.data.len() > 5000, "gambar pertama kosong: {} byte", f.data.len());
    println!("layar {w}x{h}, gambar pertama {} KB", f.data.len() / 1000);

    for (x, y) in [(16384u16, 16384u16), (49151, 32768)] {
        let want = ((x as f64 / 65535.0 * (w - 1) as f64) as i32, (y as f64 / 65535.0 * (h - 1) as f64) as i32);
        println!("dari {:?} menuju {want:?}", cursor());
        let t = Instant::now();
        r.input.send(Input::MouseMove { x, y }).unwrap();
        until("mouse bergerak", || { let c = cursor(); (c.0 - want.0).abs() <= 2 && (c.1 - want.1).abs() <= 2 }).await;
        println!("mouse sampai dalam {:?}", t.elapsed());
    }
    r.input.send(Input::Key { scancode: F24.1, extended: false, down: true }).unwrap();
    until("tombol ditekan", || is_down(F24.0)).await;
    let t = Instant::now();
    r.link.down.store(true, Relaxed);
    until("tombol dilepas saat jaringan putus", || !is_down(F24.0)).await;
    println!("tombol dilepas {:?} setelah jaringan putus", t.elapsed());
    assert!(t.elapsed() > Duration::from_millis(400), "yang diuji harus jalur viewer diam");

    r.link.down.store(false, Relaxed);
    tokio::time::sleep(Duration::from_millis(500)).await;
    r.input.send(Input::Key { scancode: F24.1, extended: false, down: true }).unwrap();
    until("tombol ditekan setelah jaringan pulih", || is_down(F24.0)).await;
    drop(r.input);
    let t = Instant::now();
    until("tombol dilepas setelah viewer pergi", || !is_down(F24.0)).await;
    println!("tombol dilepas {:?} setelah viewer pergi", t.elapsed());
    r.client.await.unwrap().unwrap();
}

/// Mengembalikan mouse dan F24 seperti semula, juga saat tes gagal.
struct Tidy { home: (i32, i32), size: (u32, u32) }
impl Drop for Tidy {
    fn drop(&mut self) {
        let abs = |v: i32, len: u32| (v as i64 * 65535 / (len as i64 - 1)).clamp(0, 65535) as u16;
        let (w, h) = self.size;
        let mut i = Injector::new(rf_media::RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 });
        i.apply(Input::Key { scancode: F24.1, extended: false, down: false });
        i.apply(Input::MouseMove { x: abs(self.home.0, w), y: abs(self.home.1, h) });
    }
}
