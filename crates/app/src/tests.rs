use crate::clip::{self, Board, Content};
use crate::control::{Answer, Control, MOST_GUESTS, Source};
use crate::files::{self, News};
use crate::host;
use crate::viewer::{self, Pass, Refused, Shared, Show, Status, Target};
use crate::words::{FORGOTTEN, NOT_IN_YET, TOO_OLD};
use rf_media::bar::{Act, Lane, Wish};
use rf_media::input::{Injector, cursor, is_down};
use rf_net::emulate::{HOST_BIND, VIEWER_BIND, free_port};
use rf_net::{EndpointAddr, Node, Options, Route, SecretKey, ServerCode, emulate::{Link, Spec}};
use rf_proto::files::Kind;
use rf_proto::msg::Input;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::{RwLock, watch};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;

/// Tombolnya sungguhan dan hanya satu, jadi tes yang memakainya bergantian.
static PRESSING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Kode sistem dan scancode tombol yang tidak dipakai program lain; F20 di Mac.
const F24: (u16, u16) = if cfg!(windows) { (0x87, 0x76) } else if cfg!(target_os = "linux") { (202, 0x76) } else { (90, 0x6B) };

struct Rig { frames: mpsc::Receiver<Show>, input: UnboundedSender<Input>, client: JoinHandle<anyhow::Result<()>>, status: mpsc::Receiver<Status>, control: Arc<Control>, link: Link, shared: Shared, host: EndpointAddr, _host: JoinHandle<()> }

fn host_with(input: bool) -> Arc<Control> { Control::new("123456".into(), input, Default::default(), || {}) }
fn pin(p: &str) -> Pass { Pass::Pin { pin: p.into(), save: false } }

async fn rig(source: Source, control: Arc<Control>, pass: Pass, server: Option<ServerCode>) -> Rig { rig_on(Spec::default(), source, control, pass, server).await }

async fn rig_on(spec: Spec, source: Source, control: Arc<Control>, pass: Pass, server: Option<ServerCode>) -> Rig { rig_with(SecretKey::generate(), spec, source, control, pass, server).await }
async fn rig_as(viewer: SecretKey, source: Source, control: Arc<Control>, pass: Pass) -> Rig { rig_with(viewer, Spec::default(), source, control, pass, None).await }

async fn rig_with(viewer: SecretKey, spec: Spec, source: Source, control: Arc<Control>, pass: Pass, server: Option<ServerCode>) -> Rig {
    let node = async |host: bool| {
        let bind = Some(if host { HOST_BIND } else { VIEWER_BIND }.parse().unwrap());
        Node::start(Options { secret: if host { SecretKey::generate() } else { viewer.clone() }, host_name: host.then(|| "uji".into()), mdns: false, bind, server: server.clone(), web: None }).await.unwrap()
    };
    let (h, v) = (node(true).await, node(false).await);
    let link = Link::start(h.endpoint.bound_sockets()[0], spec).unwrap();
    let host = EndpointAddr::new(h.endpoint.id());
    let mut addr = host.clone().with_ip_addr(link.addr);
    if let Some(s) = &server { addr = addr.with_relay_url(s.relay_url().unwrap()); }
    let c = control.clone();
    let online = server.is_some();
    let _host = tokio::spawn(async move {
        let known = async { if online { let _ = h.register(c.live(), |_| {}).await; } };
        let _ = tokio::join!(host::serve(&h, source, c.clone()), known);
    });
    let (show, frames) = mpsc::sync_channel(100_000);
    let (input, rx) = unbounded_channel();
    let (tell, status) = mpsc::channel();
    let shared = Shared::default();
    let s = shared.clone();
    let client = tokio::spawn(async move {
        let mut rx = rx;
        let r = viewer::run(&v, &Target { addr, pass, me: "PC Penguji".into() }, show, s, &mut rx, move |s| { let _ = tell.send(s); }).await;
        // Seperti aplikasinya: pamit dulu, supaya host tahu sesinya selesai dan bukan terputus.
        v.endpoint.close().await;
        r
    });
    Rig { frames, input, client, status, control, link, shared, host, _host }
}

/// Transfer file di atas `Rig`: `here` milik viewer, `there` folder unduhan host.
struct Mover { rig: Rig, here: PathBuf, there: PathBuf, wish: UnboundedSender<Wish>, knobs: Arc<files::Knobs>, news: UnboundedReceiver<(Lane, News)> }

impl Mover {
    async fn new(spec: Spec, preset: Vec<PathBuf>) -> Self { Self::over(spec, preset, Duration::ZERO).await }

    /// Dengan layar yang bergulir selama `scroll`.
    async fn over(spec: Spec, preset: Vec<PathBuf>, scroll: Duration) -> Self {
        let (here, there) = (files::tests::folder(), files::tests::folder());
        let control = host_with(true);
        let _ = (control.files.dir.set(there.clone()), control.files.preset.set(preset));
        let rig = rig_on(spec, Source::Synthetic(scroll), control, pin("123456"), None).await;
        let ((wish, wishes), (tell, news), knobs) = (unbounded_channel(), unbounded_channel(), Arc::<files::Knobs>::default());
        tokio::spawn(files::run(rig.shared.link.subscribe(), wishes, knobs.clone(), here.clone(), move |l, n| { let _ = tell.send((l, n)); }));
        Self { rig, here, there, wish, knobs, news }
    }

    /// Kabar berikutnya yang cocok; semua yang dilewati ikut dikembalikan.
    async fn until(&mut self, ok: impl Fn(&News) -> bool) -> Vec<News> {
        let mut seen = vec![];
        loop {
            match tokio::time::timeout(Duration::from_secs(30), self.news.recv()).await { Ok(Some((_, n))) => seen.push(n), _ => panic!("tidak ada kabar yang cocok: {seen:?}; {}", self.state()) }
            if ok(&seen[seen.len() - 1]) { return seen; }
        }
    }

    /// Untuk pesan tes yang gagal: keadaan sesinya, tanpa kabar rutin.
    fn state(&self) -> String {
        let told: Vec<_> = self.rig.status.try_iter().filter(|s| !matches!(s, Status::Live { .. } | Status::Access { .. })).collect();
        format!("tamu {}, sambungan {}, di host \"{}\", status {told:?}", self.rig.control.guest().is_some(), self.rig.shared.link.borrow().is_some(), self.line())
    }

    /// Yang dibaca orang di host.
    fn line(&self) -> String { self.rig.control.guest().map(|g| self.rig.control.files.moves(g.conn.remote_id()).iter().map(|m| m.title.clone()).collect::<Vec<_>>().join(" | ")).unwrap_or_default() }

    /// Orang di host menawarkan file, setelah viewernya siap.
    async fn give(&self, chosen: &[PathBuf]) {
        // Viewer baru bersiap setelah yang sedang diambilnya selesai, dan itu bisa lama di komputer yang sibuk.
        let t = Instant::now();
        while !self.rig.control.guest().is_some_and(|g| self.rig.control.files.can_give(g.conn.remote_id())) {
            assert!(t.elapsed() < Duration::from_secs(30), "viewer tidak siap ditawari: {}", self.state());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.rig.control.files.give(self.rig.control.guest().unwrap().conn.remote_id(), chosen);
    }
    fn withdraw(&self) { self.rig.control.files.withdraw(self.rig.control.guest().unwrap().conn.remote_id()); }

    async fn end(&mut self) -> News { self.until(|n| matches!(n, News::Done { .. } | News::Failed(_) | News::Idle)).await.pop().unwrap() }
}

impl Drop for Mover { fn drop(&mut self) { for d in [&self.here, &self.there] { let _ = std::fs::remove_dir_all(d); } } }

fn noise(len: usize) -> Vec<u8> { let mut s = 1u32; (0..len).map(|_| { s ^= s << 13; s ^= s >> 17; s ^= s << 5; s as u8 }).collect() }
fn names(d: &Path) -> Vec<String> { let mut v: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect(); v.sort(); v }

/// Folder berisi folder, file kosong, dan file yang namanya sudah ada di sana.
#[tokio::test(flavor = "multi_thread")]
async fn files_and_folders_arrive_whole_without_replacing_anything() {
    let mut m = Mover::new(Spec::default(), vec![]).await;
    let (src, big) = (files::tests::folder(), noise(3_000_000));
    std::fs::create_dir_all(src.join("kerja/dalam/kosong")).unwrap();
    std::fs::write(src.join("kerja/dalam/nol.txt"), "").unwrap();
    for n in 0..200 { std::fs::write(src.join(format!("kerja/{n}.txt")), format!("isi {n}")).unwrap(); }
    std::fs::write(src.join("besar.bin"), &big).unwrap();
    std::fs::write(m.there.join("besar.bin"), "milik orang di sana").unwrap();
    m.wish.send(Wish::Send(vec![src.join("besar.bin"), src.join("kerja")])).unwrap();
    assert_eq!(m.end().await, News::Done { what: "besar.bin dan 1 lainnya".into(), skipped: 0, place: None });
    assert_eq!(names(&m.there), ["besar (2).bin", "besar.bin", "kerja"]);
    assert_eq!(std::fs::read(m.there.join("besar.bin")).unwrap(), b"milik orang di sana");
    assert!(std::fs::read(m.there.join("besar (2).bin")).unwrap() == big);
    assert_eq!(names(&m.there.join("kerja")).len(), 201);
    assert_eq!(std::fs::read(m.there.join("kerja/199.txt")).unwrap(), b"isi 199");
    assert_eq!(names(&m.there.join("kerja/dalam")), ["kosong", "nol.txt"]);
    // Host mencatatnya sesaat setelah mengabari viewer.
    until("host mencatat yang diterima", || m.line() == "Diterima: besar (2).bin dan 1 lainnya").await;

    m.wish.send(Wish::Send(vec![src.join("tidak-ada.txt")])).unwrap();
    assert_eq!(m.end().await, News::Failed("Tidak menemukan tidak-ada.txt.".into()));
    std::fs::remove_dir_all(src).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn files_picked_at_the_host_come_here_and_can_be_cancelled() {
    let src = files::tests::folder();
    std::fs::write(src.join("a.bin"), noise(6_000_000)).unwrap();
    let mut m = Mover::new(Spec { kbps: 30_000, ..Default::default() }, vec![src.join("a.bin")]).await;
    let moving = |n: &News| matches!(n, News::Moving { done, .. } if *done > 200_000);
    m.wish.send(Wish::Fetch { folder: false }).unwrap();
    assert_eq!(m.until(moving).await[0], News::Choosing);
    m.knobs.turn(Lane::Get, Act::Stop);
    assert_eq!(m.end().await, News::Idle);
    until("sisa di viewer dihapus", || names(&m.here).is_empty()).await;
    until("host berhenti mengirim", || m.line().is_empty()).await;

    m.wish.send(Wish::Fetch { folder: false }).unwrap();
    assert_eq!(m.end().await, News::Done { what: "a.bin".into(), skipped: 0, place: Some(m.here.join("a.bin")) });
    assert!(std::fs::read(m.here.join("a.bin")).unwrap() == noise(6_000_000));
    assert!(m.rig.frames.try_iter().count() > 0);
    std::fs::remove_dir_all(src).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guest_who_may_only_watch_cannot_move_files() {
    let src = files::tests::folder();
    std::fs::write(src.join("a.bin"), noise(20_000_000)).unwrap();
    let mut m = Mover::new(Spec { kbps: 20_000, ..Default::default() }, vec![src.join("a.bin")]).await;
    let denied = News::Failed("PC tujuan hanya mengizinkan melihat.".into());
    m.wish.send(Wish::Fetch { folder: false }).unwrap();
    m.until(|n| matches!(n, News::Moving { .. })).await;
    m.rig.control.set_input(false);
    assert!(matches!(m.end().await, News::Failed(_)), "izin yang dicabut tidak menghentikan kiriman");
    until("sisa dihapus", || names(&m.here).is_empty()).await;
    m.wish.send(Wish::Fetch { folder: false }).unwrap();
    assert_eq!(m.end().await, denied);
    m.wish.send(Wish::Send(vec![src.join("a.bin")])).unwrap();
    assert_eq!(m.end().await, denied);
    assert!(names(&m.there).is_empty() && names(&m.here).is_empty());
    std::fs::remove_dir_all(src).unwrap();
}

/// Mengirim dan mengambil berjalan bersamaan, dan membatalkan yang satu tidak menyentuh yang lain.
#[tokio::test(flavor = "multi_thread")]
async fn sending_and_fetching_run_at_the_same_time() {
    let src = files::tests::folder();
    std::fs::write(src.join("pergi.bin"), noise(6_000_000)).unwrap();
    std::fs::write(src.join("datang.bin"), noise(5_000_000)).unwrap();
    let mut m = Mover::new(Spec { kbps: 30_000, ..Default::default() }, vec![src.join("datang.bin")]).await;
    m.wish.send(Wish::Send(vec![src.join("pergi.bin")])).unwrap();
    m.wish.send(Wish::Fetch { folder: false }).unwrap();
    let (mut at, mut both, mut done) = ([0u64; 2], false, vec![]);
    let mut line = None;
    while done.len() < 2 {
        let (l, n) = tokio::time::timeout(Duration::from_secs(30), m.news.recv()).await.expect("transfer macet").unwrap();
        match n {
            News::Moving { sending, done, .. } => { assert_eq!(sending, l == Lane::Send); at[l as usize] = done; both |= done.min(at[0]).min(at[1]) > 0; }
            News::Done { what, .. } => done.push(what),
            News::Failed(e) => panic!("{e}"),
            _ => {}
        }
        if both && line.is_none() { line = Some(m.line()); }
    }
    assert_eq!(line.unwrap_or_default(), "Menerima pergi.bin | Mengirim datang.bin", "orang di host tidak melihat keduanya");
    assert!(both, "yang kedua menunggu yang pertama selesai");
    assert!(std::fs::read(m.there.join("pergi.bin")).unwrap() == noise(6_000_000) && std::fs::read(m.here.join("datang.bin")).unwrap() == noise(5_000_000));

    m.wish.send(Wish::Send(vec![src.join("pergi.bin")])).unwrap();
    m.wish.send(Wish::Fetch { folder: false }).unwrap();
    m.until(|n| matches!(n, News::Moving { sending: false, done, .. } if *done > 200_000)).await;
    m.knobs.turn(Lane::Get, Act::Stop);
    let seen = m.until(|n| matches!(n, News::Done { .. } | News::Failed(_))).await;
    assert_eq!(seen.last(), Some(&News::Done { what: "pergi.bin".into(), skipped: 0, place: None }));
    assert_eq!((names(&m.here), names(&m.there)), (vec!["datang.bin".to_string()], vec!["pergi (2).bin".to_string(), "pergi.bin".into()]));
    std::fs::remove_dir_all(src).unwrap();
}

/// Mendahulukan file mempercepatnya di tengah kiriman, bertahan setelah menyambung ulang, dan layarnya tetap jalan.
#[tokio::test(flavor = "multi_thread")]
async fn files_can_be_put_before_the_picture() {
    let src = files::tests::folder();
    std::fs::write(src.join("a.bin"), noise(60_000_000)).unwrap();
    let mut m = Mover::over(Spec { kbps: 8_000, ..Default::default() }, vec![src.join("a.bin")], Duration::from_secs(600)).await;
    until("host mengaku mengenalnya", || m.rig.status.try_iter().any(|s| matches!(s, Status::Access { rush: true, .. }))).await;
    let line = m.rig.shared.link.borrow().clone().unwrap();
    assert!(Arc::ptr_eq(&line.rush, &m.rig.shared.rush), "pilihan di jendela sesi tidak sampai ke pengiriman dari sini");
    m.wish.send(Wish::Fetch { folder: false }).unwrap();
    m.until(|n| matches!(n, News::Moving { done, .. } if *done > 200_000)).await;
    // Laju video yang tiba di sini; layar contohnya bergulir terus, jadi biasanya memenuhi jaringan.
    let speed = async |m: &mut Mover| {
        let at = |n: &News| match n { News::Moving { done, .. } => *done, _ => panic!("{n:?}") };
        tokio::time::sleep(Duration::from_secs(4)).await;
        while m.news.try_recv().is_ok() {}
        let _ = m.rig.frames.try_iter().count();
        let (t, from) = (Instant::now(), at(&m.until(|n| matches!(n, News::Moving { .. })).await[0]));
        tokio::time::sleep(Duration::from_secs(4)).await;
        while m.news.len() > 1 { let _ = m.news.try_recv(); }
        let to = at(&m.until(|n| matches!(n, News::Moving { .. })).await[0]);
        ((to - from) as f64 / t.elapsed().as_secs_f64(), m.rig.frames.try_iter().count())
    };
    let (calm, smooth) = speed(&mut m).await;
    m.rig.shared.rush.store(true, Relaxed);
    let (fast, frames) = speed(&mut m).await;
    assert!(fast > 600_000.0 && fast > calm, "biasa {calm:.0}, didahulukan {fast:.0} byte per detik");
    assert!(frames > 8, "layar berhenti: {frames} gambar, biasanya {smooth}; file {calm:.0} lalu {fast:.0} byte per detik; minta keyframe {} kali", m.rig.shared.key_requests.load(Relaxed));

    m.rig.link.down.store(true, Relaxed);
    m.until(|n| *n == News::Paused).await;
    m.rig.link.down.store(false, Relaxed);
    m.until(|n| matches!(n, News::Moving { .. })).await;
    // Sambungan baru mencari lajunya dari awal, jadi diberi beberapa kesempatan.
    let mut again = vec![];
    while again.last().is_none_or(|s| *s < 600_000.0) {
        assert!(again.len() < 4, "pilihannya hilang setelah menyambung ulang: {again:.0?} byte per detik");
        again.push(speed(&mut m).await.0);
    }
    std::fs::remove_dir_all(src).unwrap();
}

/// Orang di PC yang dikendalikan mengirim duluan. Tidak ada yang tersimpan sebelum disetujui.
#[tokio::test(flavor = "multi_thread")]
async fn the_person_at_the_host_can_offer_files() {
    let src = files::tests::folder();
    std::fs::create_dir(src.join("foto")).unwrap();
    std::fs::write(src.join("foto/a.jpg"), noise(300_000)).unwrap();
    std::fs::write(src.join("besar.bin"), noise(6_000_000)).unwrap();
    let mut m = Mover::new(Spec { kbps: 30_000, ..Default::default() }, vec![]).await;
    // Yang hanya boleh melihat pun bisa ditawari; yang memulai orang di host sendiri.
    m.rig.control.set_input(false);
    let offered = |n: &News| matches!(n, News::Offered { .. });
    m.give(&[src.join("foto")]).await;
    assert_eq!(m.until(offered).await, [News::Offered { what: "foto".into(), bytes: 300_000 }]);
    assert_eq!(m.line(), "Ditawarkan: foto");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(names(&m.here).is_empty(), "tersimpan sebelum disetujui");
    m.knobs.turn(Lane::Get, Act::Accept);
    assert_eq!(m.end().await, News::Done { what: "foto".into(), skipped: 0, place: Some(m.here.join("foto")) });
    assert!(std::fs::read(m.here.join("foto/a.jpg")).unwrap() == noise(300_000));
    until("host tahu sudah sampai", || m.line() == "Terkirim: foto").await;

    // Ditolak.
    m.give(&[src.join("besar.bin")]).await;
    m.until(offered).await;
    m.knobs.turn(Lane::Get, Act::Refuse);
    assert_eq!(m.end().await, News::Idle);
    until("host tahu ditolak", || m.line() == "Ditolak: besar.bin").await;

    // Ditarik kembali sebelum dijawab; yang mengantre di belakangnya naik.
    m.give(&[src.join("besar.bin")]).await;
    m.until(offered).await;
    m.give(&[src.join("foto")]).await;
    m.withdraw();
    assert_eq!(m.end().await, News::Idle);
    assert_eq!(m.until(offered).await.last(), Some(&News::Offered { what: "foto".into(), bytes: 300_000 }));
    m.withdraw();
    assert_eq!(m.end().await, News::Idle);
    until("tidak ada lagi di host", || m.line().is_empty()).await;

    // Dibatalkan di tengah jalan, dari kedua sisi.
    for here in [true, false] {
        m.give(&[src.join("besar.bin")]).await;
        m.until(offered).await;
        m.knobs.turn(Lane::Get, Act::Accept);
        m.until(|n| matches!(n, News::Moving { done, .. } if *done > 200_000)).await;
        if here { m.knobs.turn(Lane::Get, Act::Stop); assert_eq!(m.end().await, News::Idle); } else { m.withdraw(); assert_eq!(m.end().await, News::Failed("Dibatalkan di PC tujuan.".into())); }
        until("sisanya dihapus", || names(&m.here) == ["foto"]).await;
        until("host tahu sudah batal", || m.line() == if here { "Dibatalkan di sana: besar.bin" } else { "" }).await;
    }
    std::fs::remove_dir_all(src).unwrap();
}

/// Tawaran menunggu yang sedang diambil, dan yang sudah diterima dilanjutkan setelah putus.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_waits_its_turn_and_survives_a_drop() {
    let src = files::tests::folder();
    std::fs::write(src.join("diminta.bin"), noise(3_000_000)).unwrap();
    std::fs::write(src.join("hadiah.bin"), noise(8_000_000)).unwrap();
    let mut m = Mover::new(Spec { kbps: 16_000, ..Default::default() }, vec![src.join("diminta.bin")]).await;
    let at = |n: &News| if let News::Moving { done, .. } = n { *done } else { 0 };
    m.wish.send(Wish::Fetch { folder: false }).unwrap();
    m.until(|n| at(n) > 100_000).await;
    m.give(&[src.join("hadiah.bin")]).await;
    let seen = m.until(|n| matches!(n, News::Offered { .. })).await;
    assert!(seen.iter().any(|n| matches!(n, News::Done { what, .. } if what == "diminta.bin")), "tawaran menyela yang sedang berjalan: {seen:?}");
    m.knobs.turn(Lane::Get, Act::Accept);
    m.until(|n| at(n) > 3_000_000).await;
    m.rig.link.down.store(true, Relaxed);
    let before = m.until(|n| *n == News::Paused).await.iter().map(at).max().unwrap().max(3_000_000);
    m.rig.link.down.store(false, Relaxed);
    let after = m.until(|n| at(n) > 0).await;
    assert!(at(&after[after.len() - 1]) >= before, "mulai lagi dari awal: {after:?}");
    assert_eq!(m.end().await, News::Done { what: "hadiah.bin".into(), skipped: 0, place: Some(m.here.join("hadiah.bin")) });
    assert!(std::fs::read(m.here.join("hadiah.bin")).unwrap() == noise(8_000_000), "isi rusak setelah disambung");
    std::fs::remove_dir_all(src).unwrap();
}

/// Seperti dari HP Android: filenya sudah terbuka, tanpa letak, dengan nama apa adanya.
#[tokio::test(flavor = "multi_thread")]
async fn files_given_already_open_arrive_and_continue_after_a_drop() {
    let src = files::tests::folder();
    std::fs::write(src.join("x"), noise(8_000_000)).unwrap();
    std::fs::write(src.join("y"), "catatan").unwrap();
    let open = |n: &str| Arc::new(std::fs::File::open(src.join(n)).unwrap());
    let mut m = Mover::new(Spec { kbps: 16_000, ..Default::default() }, vec![]).await;
    let at = |n: &News| if let News::Moving { done, .. } = n { *done } else { 0 };
    m.wish.send(Wish::Give(vec![("foto 1/2.jpg".into(), open("x")), ("catatan.txt".into(), open("y"))])).unwrap();
    m.until(|n| at(n) > 3_000_000).await;
    m.rig.link.down.store(true, Relaxed);
    let before = m.until(|n| *n == News::Paused).await.iter().map(at).max().unwrap().max(3_000_000);
    m.rig.link.down.store(false, Relaxed);
    let after = m.until(|n| at(n) > 0).await;
    assert!(at(&after[after.len() - 1]) >= before, "mulai lagi dari awal: {after:?}");
    assert_eq!(m.end().await, News::Done { what: "foto 1_2.jpg dan 1 lainnya".into(), skipped: 0, place: None });
    assert!(std::fs::read(m.there.join("foto 1_2.jpg")).unwrap() == noise(8_000_000), "isi rusak setelah disambung");
    assert_eq!(std::fs::read(m.there.join("catatan.txt")).unwrap(), b"catatan");
    std::fs::remove_dir_all(src).unwrap();
}

/// Jaringan putus sampai sesinya mati: kiriman lanjut dari byte terakhir.
#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_continues_after_the_session_reconnects() {
    let src = files::tests::folder();
    std::fs::write(src.join("a.bin"), noise(8_000_000)).unwrap();
    let mut m = Mover::new(Spec { kbps: 16_000, ..Default::default() }, vec![src.join("a.bin")]).await;
    let at = |n: &News| if let News::Moving { done, .. } = n { *done } else { 0 };
    m.wish.send(Wish::Fetch { folder: false }).unwrap();
    m.until(|n| at(n) > 3_000_000).await;
    m.rig.link.down.store(true, Relaxed);
    let before = m.until(|n| *n == News::Paused).await.iter().map(at).max().unwrap().max(3_000_000);
    m.rig.link.down.store(false, Relaxed);
    let after = m.until(|n| at(n) > 0).await;
    assert!(at(&after[after.len() - 1]) >= before, "mulai lagi dari awal: {after:?}");
    assert!(!after.contains(&News::Choosing), "bertanya lagi di layar PC tujuan");
    assert_eq!(m.end().await, News::Done { what: "a.bin".into(), skipped: 0, place: Some(m.here.join("a.bin")) });
    assert!(std::fs::read(m.here.join("a.bin")).unwrap() == noise(8_000_000), "isi rusak setelah disambung");
    assert_eq!(names(&m.here), ["a.bin"]);
    std::fs::remove_dir_all(src).unwrap();
}

/// Clipboard tiruan, supaya tes tidak mengganti isi clipboard orang yang menjalankannya.
#[derive(Default)]
struct Paper { now: Mutex<(u64, Option<Content>)>, /** Yang datang dari seberang. */ came: Mutex<Vec<Content>> }

impl Paper {
    fn copy(&self, c: Content) { let mut n = self.now.lock().unwrap(); *n = (n.0 + 1, Some(c)); }
    fn came(&self) -> Vec<Content> { self.came.lock().unwrap().clone() }
}

impl Board for Paper {
    fn count(&self) -> u64 { self.now.lock().unwrap().0 }
    fn read(&self) -> anyhow::Result<Option<Content>> { Ok(self.now.lock().unwrap().1.clone()) }
    fn put(&self, c: &Content) -> anyhow::Result<()> { self.copy(c.clone()); self.came.lock().unwrap().push(c.clone()); Ok(()) }
}

fn text(t: &str) -> Content { Content { kind: Kind::Text, data: t.into() } }
fn image(len: usize) -> Content { Content { kind: Kind::Image, data: noise(len) } }

/// Mematikan clipboard berlaku untuk seluruh proses, jadi tesnya tidak boleh bersamaan dengan yang lain.
static SHARING: RwLock<()> = RwLock::const_new(());

/// Dua clipboard di atas `Rig`. `front`: jendela sesinya sedang dipakai.
struct Desk { rig: Rig, here: Arc<Paper>, there: Arc<Paper>, front: watch::Sender<bool> }

impl Desk {
    /// Kedua clipboard sudah berisi sesuatu sebelum sesinya dimulai.
    async fn new(spec: Spec, input: bool, front: bool) -> Self {
        let (here, there, control) = (Arc::<Paper>::default(), Arc::<Paper>::default(), host_with(input));
        here.copy(text("lama di sini"));
        there.copy(text("lama di sana"));
        let _ = control.files.board.set(there.clone());
        let rig = rig_on(spec, Source::Synthetic(Duration::ZERO), control, pin("123456"), None).await;
        let (front, used) = watch::channel(front);
        tokio::spawn(clip::run(rig.shared.link.subscribe(), used, here.clone()));
        until("sesi mengenal clipboard", || rig.shared.link.borrow().as_ref().is_some_and(|l| l.clip == input)).await;
        Self { rig, here, there, front }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_copied_on_one_side_can_be_pasted_on_the_other() {
    let _shared = SHARING.read().await;
    let d = Desk::new(Spec::default(), true, true).await;
    // Yang disalin sebelum tersambung boleh langsung ditempel di sana, tapi tidak sebaliknya.
    until("salinan lama sampai di host", || d.there.came() == [text("lama di sini")]).await;
    assert!(d.here.came().is_empty(), "isi clipboard host bocor begitu tersambung");
    d.here.copy(text("satu\ndua é 你 😀"));
    until("teks sampai di host", || d.there.came().last() == Some(&text("satu\ndua é 你 😀"))).await;
    d.there.copy(image(700_000));
    until("gambar sampai di sini", || d.here.came() == [image(700_000)]).await;
    d.there.copy(text(&"panjang ".repeat(40_000)));
    until("teks panjang sampai di sini", || d.here.came().len() == 2).await;
    assert!(d.here.came()[1] == text(&"panjang ".repeat(40_000)));
    // Yang kosong dan yang terlalu besar tidak dikirim, dan tidak menghentikan yang berikutnya.
    d.here.copy(text(""));
    tokio::time::sleep(Duration::from_millis(500)).await;
    d.here.copy(text(&"x".repeat(5 << 20)));
    tokio::time::sleep(Duration::from_millis(500)).await;
    d.here.copy(text("akhir"));
    until("yang terakhir sampai", || d.there.came().last() == Some(&text("akhir"))).await;
    // Tidak ada yang dikirim balik.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!((d.there.came().len(), d.here.came().len()), (3, 2), "salinan berputar");
    assert!(d.rig.frames.try_iter().count() > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_in_the_background_leaves_the_clipboard_alone() {
    let _shared = SHARING.read().await;
    let d = Desk::new(Spec::default(), true, false).await;
    d.here.copy(text("pribadi"));
    d.there.copy(text("orang di sana"));
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(d.here.came().is_empty() && d.there.came().is_empty());
    // Jendelanya dipakai: yang terakhir disalin di sini ikut, yang lama di sana tidak menimpanya.
    d.front.send_replace(true);
    until("salinan ikut ke host", || d.there.came() == [text("pribadi")]).await;
    // Pindah jendela tepat setelah menyalin di host.
    tokio::time::sleep(Duration::from_millis(300)).await;
    d.there.copy(text("untuk dibawa"));
    d.front.send_replace(false);
    until("salinan ikut dibawa", || d.here.came() == [text("untuk dibawa")]).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    d.there.copy(text("sesudah ditinggal"));
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(d.here.came().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guest_who_may_only_watch_never_sees_the_clipboard() {
    let _shared = SHARING.read().await;
    let d = Desk::new(Spec::default(), false, true).await;
    d.there.copy(text("rahasia"));
    d.here.copy(text("titipan"));
    tokio::time::sleep(Duration::from_millis(800)).await;
    d.rig.control.set_input(true);
    until("salinan di sini sampai", || d.there.came() == [text("titipan")]).await;
    assert!(d.here.came().is_empty(), "yang disalin selagi dilarang ikut terkirim");
    // Izin yang dicabut berlaku seketika, juga untuk yang tidak bertanya dulu.
    let line = d.rig.shared.link.borrow().clone().unwrap();
    d.rig.control.set_input(false);
    assert!(clip::give(&line, &text("memaksa")).await.unwrap_err().to_string().contains("tidak berbagi"));
    d.there.copy(text("rahasia lagi"));
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(d.here.came().is_empty() && d.there.came().len() == 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn sharing_can_be_switched_off_during_a_session() {
    let _alone = SHARING.write().await;
    let d = Desk::new(Spec::default(), true, true).await;
    until("salinan pertama sampai", || d.there.came().len() == 1).await;
    clip::set_on(false);
    until("viewer diberi tahu", || d.rig.shared.link.borrow().as_ref().is_some_and(|l| !l.clip)).await;
    d.here.copy(text("satu"));
    d.there.copy(text("dua"));
    tokio::time::sleep(Duration::from_millis(600)).await;
    let quiet = d.here.came().is_empty() && d.there.came().len() == 1;
    clip::set_on(true);
    assert!(quiet, "clipboard tetap dibagikan setelah dimatikan");
    until("dibagikan lagi", || d.there.came().last() == Some(&text("satu"))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_on_its_way_stops_when_control_is_taken_back() {
    let _shared = SHARING.read().await;
    let d = Desk::new(Spec { kbps: 8000, ..Default::default() }, true, true).await;
    until("salinan pertama sampai", || d.there.came().len() == 1).await;
    let line = d.rig.shared.link.borrow().clone().unwrap();
    let picture = image(3_000_000);
    let (r, _) = tokio::join!(clip::give(&line, &picture), async { tokio::time::sleep(Duration::from_millis(800)).await; d.rig.control.set_input(false); });
    assert!(r.is_err() && d.there.came().len() == 1, "gambar tetap terpasang setelah izinnya dicabut");
}

/// Gambar besar di jaringan lambat tidak menahan salinan berikutnya, di kedua arah.
#[tokio::test(flavor = "multi_thread")]
async fn a_newer_copy_replaces_one_still_on_its_way() {
    let _shared = SHARING.read().await;
    let d = Desk::new(Spec { kbps: 4000, ..Default::default() }, true, true).await;
    until("salinan pertama sampai", || d.there.came().len() == 1).await;
    for (from, to) in [(&d.here, &d.there), (&d.there, &d.here)] {
        from.copy(image(8_000_000));
        tokio::time::sleep(Duration::from_millis(1200)).await;
        from.copy(text("lebih baru"));
        until("yang lebih baru sampai", || to.came().last() == Some(&text("lebih baru"))).await;
        assert!(to.came().iter().all(|c| c.kind == Kind::Text), "gambarnya sudah sampai, jadi tidak ada yang diuji");
        // Isi yang sama tidak dikirim balik, jadi arah berikutnya perlu isi lain.
        from.copy(text("jeda"));
        until("jeda sampai", || to.came().last() == Some(&text("jeda"))).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_made_while_disconnected_arrives_after_reconnecting() {
    let _shared = SHARING.read().await;
    let d = Desk::new(Spec::default(), true, true).await;
    until("salinan pertama sampai", || d.there.came().len() == 1).await;
    d.rig.link.down.store(true, Relaxed);
    d.here.copy(text("selagi putus"));
    let t = Instant::now();
    while d.rig.shared.link.borrow().is_some() { assert!(t.elapsed() < Duration::from_secs(20), "sesi tidak dinyatakan putus"); tokio::time::sleep(Duration::from_millis(50)).await; }
    d.rig.link.down.store(false, Relaxed);
    until("sampai setelah tersambung", || d.there.came().last() == Some(&text("selagi putus"))).await;
}

async fn until(what: &str, ok: impl Fn() -> bool) {
    let t = Instant::now();
    while !ok() {
        // Longgar, karena semua tes berjalan bersamaan dan komputernya bisa sedang sibuk.
        assert!(t.elapsed() < Duration::from_secs(10), "tidak terjadi: {what}; kursor di {:?}", cursor());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_pin_sees_nothing() {
    let r = rig(Source::Synthetic(Duration::ZERO), host_with(true), pin("654321"), None).await;
    let e = tokio::time::timeout(Duration::from_secs(10), r.client).await.unwrap().unwrap().unwrap_err();
    assert!(e.is::<Refused>(), "{e:#}");
    assert!(r.frames.try_iter().next().is_none(), "layar bocor sebelum PIN benar");
}

/// Izin input diganti di tengah sesi, lalu host mengakhiri sesi.
#[tokio::test(flavor = "multi_thread")]
async fn host_controls_a_running_session() {
    let _alone = PRESSING.lock().await;
    let r = rig(Source::Synthetic(Duration::ZERO), host_with(false), pin("123456"), None).await;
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
    // Mac yang belum memberi izin Aksesibilitas mengabaikannya.
    if rf_media::permit::input() { until("input diizinkan", || is_down(F24.0)).await; }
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
    let r = rig(Source::Synthetic(Duration::ZERO), control, pin("123456"), None).await;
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
    let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).with_ansi(false).try_init();
    let dir = std::env::temp_dir().join(format!("rf-inti-{}", SecretKey::generate().public().fmt_short()));
    unsafe { std::env::set_var("FALDESK_DATA", &dir) };
    let name = format!("UJI-{}", SecretKey::generate().public().fmt_short());
    let h = Node::start(Options { secret: SecretKey::generate(), host_name: Some(name.clone()), mdns: true, bind: None, server: None, web: None }).await.unwrap();
    tokio::spawn(async move { let _ = host::serve(&h, Source::Synthetic(Duration::ZERO), host_with(true)).await; });
    // PC yang hanya bisa dicapai lewat server, sama sekali tidak terlihat di LAN.
    let server = rf_server::Server::start(rf_server::Config { listen: "127.0.0.1".parse().unwrap(), port: free_port(), public: "127.0.0.1".into(), behind: None, admin: None, data: dir.join("server") }).await.unwrap();
    let code = server.code.clone();
    let far = Node::start(Options { secret: SecretKey::generate(), host_name: Some("JAUH".into()), mdns: false, bind: Some(HOST_BIND.parse().unwrap()), server: Some(code.clone()), web: None }).await.unwrap();
    let (tell_id, far_id) = tokio::sync::oneshot::channel();
    tokio::spawn(async move { tokio::select! { _ = host::serve(&far, Source::Synthetic(Duration::ZERO), host_with(true)) => {}, _ = far.register(tokio::sync::watch::channel(None).1, |id| { let _ = tell_id.send(id); }) => {} } });
    let far_id = tokio::time::timeout(Duration::from_secs(15), far_id).await.expect("PC jauh tidak terdaftar").unwrap();
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let core = Core::start(Source::Synthetic(Duration::ZERO), || {}).unwrap();
        let wait = |what: &str, ok: &dyn Fn() -> bool| { let t = Instant::now(); while !ok() { assert!(t.elapsed() < Duration::from_secs(20), "tidak terjadi: {what}"); std::thread::sleep(Duration::from_millis(20)); } };
        wait("host muncul di daftar LAN", &|| core.view().lan.iter().any(|p| p.name == name));
        let failed = |to: To, p: &str| {
            core.connect(to, pin(p));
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
        // Orang di sana mengizinkan seterusnya, jadi loginnya tersimpan di kedua sisi.
        control.set_askable(true);
        core.connect(To::Typed(name.clone()), Pass::Ask);
        assert_eq!(core.view().join, Join::Busy);
        wait("permintaan sampai", &|| control.request().is_some());
        control.answer(control.request().unwrap().no, Answer::Always);
        wait("sesi terbuka", &|| core.view().join == Join::Idle && control.guest().is_some());
        assert!(core.view().prefs.has_login_at(&name));
        assert_eq!(core.view().prefs.recent[0].target, name);
        assert_eq!(control.guest().unwrap().name, core.view().prefs.name);
        std::thread::sleep(Duration::from_secs(1));
        control.kick();
        wait("alasan berakhir tampil", &|| core.view().note.as_deref() == Some("Sesi diakhiri oleh PC tujuan."));
        wait("sesi pertama selesai", &|| core.view().sessions == 0 && control.guest().is_none());
        core.connect(To::Typed(name.clone()), Pass::Saved);
        wait("masuk lagi tanpa ditanya", &|| core.view().sessions == 1 && control.guest().is_some());
        assert!(control.request().is_none());
        control.kick();
        wait("sesi kedua selesai", &|| core.view().sessions == 0 && control.guest().is_none());
        control.forget(control.known()[0].key);
        core.connect(To::Typed(name.clone()), Pass::Saved);
        wait("login yang dihapus ditolak", &|| matches!(core.view().join, Join::NeedPin(_)));
        assert!(!core.view().prefs.has_login_at(&name), "lain kali harus langsung minta PIN");
    }).await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

/// Dua PC tanpa perantara, supaya viewer yang sama bisa mencoba berkali-kali.
struct Two { host: Arc<Node>, viewer: Arc<Node>, control: Arc<Control> }

/// Sesi yang berhasil; viewer pamit saat nilai ini dilepas.
struct Entered { saved: bool, _input: UnboundedSender<Input>, _frames: mpsc::Receiver<Show> }

impl Two {
    async fn new() -> Self { Self::with(Source::Synthetic(Duration::ZERO)).await }

    async fn with(source: Source) -> Self {
        let control = host_with(true);
        control.set_askable(true);
        Self::over(source, control).await
    }

    async fn over(source: Source, control: Arc<Control>) -> Self {
        let node = async |host: bool| Arc::new(Node::start(Options { secret: SecretKey::generate(), host_name: host.then(|| "uji".into()), mdns: false, bind: Some("127.0.0.1:0".parse().unwrap()), server: None, web: None }).await.unwrap());
        let (host, viewer) = (node(true).await, node(false).await);
        let (h, c) = (host.clone(), control.clone());
        tokio::spawn(async move { let _ = host::serve(&h, source, c).await; });
        Self { host, viewer, control }
    }

    async fn enter(&self, pass: Pass) -> Result<Entered, String> { self.enter_as(&self.viewer, pass).await }

    /// Dari PC lain lagi, dengan identitasnya sendiri.
    async fn other(&self) -> Arc<Node> { Arc::new(Node::start(Options { secret: SecretKey::generate(), host_name: None, mdns: false, bind: Some("127.0.0.1:0".parse().unwrap()), server: None, web: None }).await.unwrap()) }

    async fn enter_as(&self, viewer: &Arc<Node>, pass: Pass) -> Result<Entered, String> {
        let addr = EndpointAddr::new(self.host.endpoint.id()).with_ip_addr(self.host.endpoint.bound_sockets()[0]);
        let ((_input, mut rx), (show, _frames), (tell, mut told)) = (unbounded_channel(), mpsc::sync_channel(100_000), unbounded_channel());
        let v = viewer.clone();
        let run = tokio::spawn(async move { viewer::run(&v, &Target { addr, pass, me: "PC\u{202E} Penguji\n".into() }, show, Shared::default(), &mut rx, move |s| if let Status::Connected { saved, .. } = s { let _ = tell.send(saved); }).await });
        match tokio::time::timeout(Duration::from_secs(15), told.recv()).await.expect("tidak ada jawaban") {
            Some(saved) => Ok(Entered { saved, _input, _frames }),
            None => Err(format!("{:#}", run.await.unwrap().unwrap_err())),
        }
    }

    /// Meminta izin, dan orang di host menjawab.
    async fn ask(&self, a: Answer) -> Result<Entered, String> {
        let answer = async {
            until("permintaan sampai", || self.control.request().is_some()).await;
            let r = self.control.request().unwrap();
            assert_eq!(r.name, "PC Penguji");
            assert!(self.control.guest().is_none(), "masuk sebelum diizinkan");
            self.control.answer(r.no + 1, Answer::Always);
            assert_eq!(self.control.request().unwrap(), r, "jawaban untuk permintaan lain ikut dipakai");
            self.control.answer(r.no, a);
        };
        tokio::join!(self.enter(Pass::Ask), answer).0
    }

    async fn gone(&self) { until("sesi berakhir", || self.control.guest().is_none()).await; }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_at_the_host_can_let_a_viewer_in_without_a_pin() {
    let t = Two::new().await;
    let refused = |r: Result<Entered, String>| r.err().expect("masuk padahal tidak boleh");
    assert_eq!(refused(t.enter(Pass::Saved).await), FORGOTTEN);
    assert!(refused(t.ask(Answer::No).await).contains("ditolak"));
    let s = t.ask(Answer::Once).await.unwrap();
    assert!(!s.saved && t.control.known().is_empty());
    // Izin sekali pakai habis begitu viewer pamit.
    drop(s);
    t.gone().await;
    assert_eq!(refused(t.enter(Pass::Saved).await), FORGOTTEN);

    assert!(t.ask(Answer::Always).await.unwrap().saved);
    t.gone().await;
    let s = t.enter(Pass::Saved).await.unwrap();
    assert!(s.saved && t.control.request().is_none());
    assert_eq!(t.control.known()[0].name, "PC Penguji");
    // Pintu yang ditutup berlaku juga untuk login tersimpan.
    t.control.set_open(false);
    t.gone().await;
    assert!(refused(t.enter(Pass::Saved).await).contains("tidak menerima"));
    t.control.set_open(true);
    t.control.forget(t.viewer.endpoint.id());
    assert_eq!(refused(t.enter(Pass::Saved).await), FORGOTTEN);
    t.control.set_askable(false);
    assert!(refused(t.enter(Pass::Ask).await).contains("hanya menerima PIN"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_is_saved_only_with_the_right_pin_and_when_asked() {
    let t = Two::new().await;
    let with = |p: &str, save| t.enter(Pass::Pin { pin: p.into(), save });
    assert!(with("000000", true).await.is_err());
    assert!(!with("123456", false).await.unwrap().saved);
    assert!(t.control.known().is_empty());
    assert!(with("123456", true).await.unwrap().saved);
    t.gone().await;
    t.control.set_pin("999999".into());
    assert!(t.enter(Pass::Saved).await.unwrap().saved, "PIN baru tidak boleh membatalkan login tersimpan");
}

impl Entered {
    /// Gambar yang sampai sejak terakhir dihitung.
    fn frames(&self) -> usize { self._frames.try_iter().filter(|s| matches!(s, Show::Frame(_))).count() }
}

/// Beberapa orang sekaligus: semuanya melihat layar, dan perginya satu orang tidak mengganggu yang lain.
#[tokio::test(flavor = "multi_thread")]
async fn several_people_can_be_connected_at_once() {
    let t = Two::new().await;
    let (mut nodes, mut all) = (vec![], vec![]);
    for _ in 0..MOST_GUESTS {
        let n = t.other().await;
        all.push(t.enter_as(&n, pin("123456")).await.unwrap());
        nodes.push(n);
    }
    assert_eq!(t.control.guests().len(), MOST_GUESTS);
    // Termasuk yang datang saat layarnya sudah diam.
    for (n, g) in all.iter().enumerate() { until(&format!("tamu {n} melihat layar"), || g.frames() > 0).await; }
    assert!(t.enter(pin("123456")).await.err().unwrap().contains("sudah dikendalikan 5 orang"));

    // Yang diputuskan hanya satu.
    let gone = t.control.guests()[1].clone();
    t.control.kick_one(gone.no());
    until("hanya satu yang pergi", || t.control.guests().len() == MOST_GUESTS - 1).await;
    assert!(!t.control.guests().iter().any(|g| g.key() == gone.key()));
    assert!(t.enter(pin("123456")).await.is_ok(), "tempatnya tidak kosong lagi");
    // Viewer yang sama menyambung ulang menggantikan dirinya sendiri, bukan orang lain.
    let before = t.control.guests().len();
    let _again = t.enter_as(&nodes[0], pin("123456")).await.unwrap();
    assert!(t.control.guests().len() <= before);
    for n in 2..MOST_GUESTS { assert!(t.control.guests().iter().any(|g| g.key() == nodes[n].endpoint.id()), "tamu {n} ikut terputus"); }
}

/// Layar yang bergulir tetap lancar di semua tamu, dengan satu tangkapan bersama.
#[tokio::test(flavor = "multi_thread")]
async fn every_guest_sees_a_moving_screen() {
    let t = Two::with(Source::Synthetic(Duration::from_secs(600))).await;
    let (a, b) = (t.other().await, t.other().await);
    let (a, b) = (t.enter_as(&a, pin("123456")).await.unwrap(), t.enter_as(&b, pin("123456")).await.unwrap());
    let mut seen = [0, 0];
    let began = Instant::now();
    while seen.iter().any(|n| *n < 40) {
        assert!(began.elapsed() < Duration::from_secs(20), "gambar yang sampai hanya {seen:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
        seen = [seen[0] + a.frames(), seen[1] + b.frames()];
    }
    // Yang tertinggal tidak menahan yang lain: yang satu pergi, yang lain tetap bergerak.
    drop(a);
    b.frames();
    until("yang tersisa tetap bergerak", || b.frames() > 0).await;
}

/// Windows menolak tangkapan layar kedua di proses yang sama, jadi dua tamu harus berbagi.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "membaca layar sungguhan"]
async fn two_guests_share_the_real_screen() {
    let t = Two::with(Source::Screen(0)).await;
    t.control.set_input(false);
    let (a, b) = (t.other().await, t.other().await);
    let a = t.enter_as(&a, pin("123456")).await.unwrap();
    until("tamu pertama melihat layar", || a.frames() > 0).await;
    let b = t.enter_as(&b, pin("123456")).await.unwrap();
    until("tamu kedua melihat layar", || b.frames() > 0).await;
    drop(a);
    let c = t.enter(pin("123456")).await.unwrap();
    until("yang datang setelah tamu pertama pergi", || c.frames() > 0).await;
}

/// Password permanen berlaku di samping PIN, dan hanya selama belum dihapus.
#[tokio::test(flavor = "multi_thread")]
async fn a_permanent_password_works_next_to_the_pin() {
    let t = Two::new().await;
    let with = |p: &str, save| t.enter(Pass::Password { password: p.into(), save });
    assert!(with("rahasia kantor", false).await.err().unwrap().contains("belum punya password"));
    t.control.set_password(Some(rf_net::pair::stretch("rahasia kantor", t.host.endpoint.id().as_bytes()).unwrap()));
    assert_eq!(with("rahasia Kantor", false).await.err().unwrap(), crate::words::WRONG_PASSWORD);
    assert!(with("123456", false).await.is_err(), "PIN diterima sebagai password");
    assert!(t.enter(pin("rahasia kantor")).await.is_err(), "password diterima sebagai PIN");
    assert!(!with("rahasia kantor", false).await.unwrap().saved);
    t.gone().await;
    t.control.set_pin("999999".into());
    assert!(with("rahasia kantor", true).await.unwrap().saved, "PIN baru membatalkan password");
    t.gone().await;
    t.control.set_password(None);
    assert!(with("rahasia kantor", false).await.is_err());
}

/// Permintaan yang dibatalkan harus hilang dari layar, dan yang beruntun ditahan.
#[tokio::test(flavor = "multi_thread")]
async fn requests_disappear_when_cancelled_and_cannot_flood_the_host() {
    let t = Two::new().await;
    for _ in 0..5 {
        tokio::select! { _ = t.enter(Pass::Ask) => panic!("terjawab sendiri"), _ = until("permintaan sampai", || t.control.request().is_some()) => {} }
        // `enter` dilepas, tapi tugasnya masih jalan sampai inputnya habis.
        t.control.answer(t.control.request().unwrap().no, Answer::No);
        until("permintaan hilang", || t.control.request().is_none()).await;
    }
    assert!(t.enter(Pass::Ask).await.err().unwrap().contains("terlalu banyak permintaan"));
    assert!(t.enter(pin("123456")).await.is_ok(), "PIN harus tetap bisa dipakai");
}

/// Versi 0.2.0 hanya mengenal ALPN pertama dan hanya bisa memakai PIN.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_host_still_works_with_a_pin() {
    let t = Two::new().await;
    t.host.endpoint.set_alpns(vec![rf_proto::ALPN.to_vec()]);
    for p in [Pass::Ask, Pass::Saved] { assert_eq!(t.enter(p).await.err().unwrap(), TOO_OLD); }
    assert!(t.enter(pin("123456")).await.is_ok());
}

/// Jaringan putus lebih lama dari umur koneksinya: yang sudah diizinkan kembali
/// tanpa bertanya lagi.
#[tokio::test(flavor = "multi_thread")]
async fn an_approved_viewer_returns_after_a_network_drop_without_asking_again() {
    let control = host_with(true);
    control.set_askable(true);
    let r = rig(Source::Synthetic(Duration::ZERO), control, Pass::Ask, None).await;
    until("permintaan sampai", || r.control.request().is_some()).await;
    r.control.answer(r.control.request().unwrap().no, Answer::Once);
    let connected = |r: &Rig| r.status.try_iter().any(|s| matches!(s, Status::Connected { .. }));
    until("tersambung", || connected(&r)).await;
    r.link.down.store(true, Relaxed);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(r.control.guest().is_none(), "koneksi lama masih dianggap hidup");
    r.link.down.store(false, Relaxed);
    let t = Instant::now();
    while !connected(&r) {
        assert!(r.control.request().is_none(), "bertanya lagi");
        assert!(t.elapsed() < Duration::from_secs(15), "tidak menyambung ulang");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Kabar terakhir tentang layar hitam di viewer.
async fn dark_becomes(r: &Rig, want: Option<bool>) {
    let last = Mutex::new(None);
    until(&format!("viewer tahu layarnya {want:?}"), || {
        for s in r.status.try_iter() { if let Status::Access { dark, .. } = s { *last.lock().unwrap() = Some(dark); } }
        *last.lock().unwrap() == Some(want)
    }).await;
}

/// Layar tiruan, jadi monitor yang menjalankan tesnya tidak ikut hitam.
#[tokio::test(flavor = "multi_thread")]
async fn the_screen_goes_black_only_with_permission_and_never_outlives_the_session() {
    let r = rig(Source::Synthetic(Duration::ZERO), host_with(true), pin("123456"), None).await;
    let ask = |on| r.input.send(Input::Dark(on)).unwrap();
    dark_becomes(&r, None).await;
    ask(true);
    tokio::time::sleep(Duration::from_millis(500)).await;
    r.control.set_dark_allowed(true);
    dark_becomes(&r, Some(false)).await;
    ask(true);
    dark_becomes(&r, Some(true)).await;
    ask(false);
    dark_becomes(&r, Some(false)).await;

    // Dicabut di tengah jalan, lalu diizinkan lagi: tidak kembali hitam sendiri.
    for allow in [Control::set_input as fn(&Control, bool), Control::set_dark_allowed] {
        ask(true);
        dark_becomes(&r, Some(true)).await;
        allow(&r.control, false);
        dark_becomes(&r, None).await;
        allow(&r.control, true);
        dark_becomes(&r, Some(false)).await;
    }
    ask(true);
    dark_becomes(&r, Some(true)).await;
    drop(r.input);
    r.client.await.unwrap().unwrap();
    until("layarnya tampil lagi setelah sesi selesai", || r.control.dark(false) == Some(false)).await;
}

/// Jaringan yang putus tidak boleh memperlihatkan layarnya.
#[tokio::test(flavor = "multi_thread")]
async fn the_screen_stays_black_until_the_viewer_comes_back() {
    let r = rig(Source::Synthetic(Duration::ZERO), host_with(true), pin("123456"), None).await;
    r.control.set_dark_allowed(true);
    dark_becomes(&r, Some(false)).await;
    r.input.send(Input::Dark(true)).unwrap();
    dark_becomes(&r, Some(true)).await;
    r.link.down.store(true, Relaxed);
    until("koneksinya dinyatakan putus", || r.control.guest().is_none()).await;
    assert_eq!(r.control.dark(false), Some(true), "layar terlihat begitu jaringannya putus");
    r.link.down.store(false, Relaxed);
    until("viewer kembali", || r.control.guest().is_some()).await;
    dark_becomes(&r, Some(true)).await;
    r.control.kick();
    until("layarnya tampil lagi setelah diakhiri dari sini", || r.control.dark(false) == Some(false)).await;
}

/// Layar kunci: gambar dan input pindah ke pembantu, lalu kembali, tanpa sesinya putus.
#[cfg(all(windows, not(soft)))]
#[tokio::test(flavor = "multi_thread")]
async fn a_locked_screen_is_seen_and_clicked_through_the_agent() {
    /// Hanya layar tiruan tes ini yang bisa "terkunci". Diam, jadi gambar baru hanya datang saat berpindah.
    const STILL: Duration = Duration::from_nanos(1);
    let _alone = PRESSING.lock().await;
    struct Unlock;
    impl Drop for Unlock { fn drop(&mut self) { *host::LOCKED.lock().unwrap() = None; } }
    let _agent = crate::agent::tests::Fake::start().await;
    let r = rig(Source::Synthetic(STILL), host_with(true), pin("123456"), None).await;
    until("gambar pertama", || r.frames.try_iter().any(|s| matches!(s, Show::Frame(_)))).await;
    let quiet = async || { let t = Instant::now(); let mut last = Instant::now(); while last.elapsed() < Duration::from_millis(700) && t.elapsed() < Duration::from_secs(8) { if r.frames.try_iter().count() > 0 { last = Instant::now(); } tokio::time::sleep(Duration::from_millis(20)).await; } };
    let _tidy = (Unlock, ReleaseF24);
    let press = |down| r.input.send(Input::Key { scancode: F24.1, extended: false, down }).unwrap();
    for locked in [true, false, true] {
        quiet().await;
        *host::LOCKED.lock().unwrap() = locked.then_some(STILL);
        until(&format!("gambar setelah terkunci={locked}"), || r.frames.try_iter().any(|s| matches!(s, Show::Frame(_)))).await;
        press(true);
        until("tombol sampai", || is_down(F24.0)).await;
        press(false);
        until("tombol dilepas", || !is_down(F24.0)).await;
    }
    // Yang masih ditekan saat kuncinya terbuka tidak boleh tersangkut.
    press(true);
    until("ditekan di layar kunci", || is_down(F24.0)).await;
    *host::LOCKED.lock().unwrap() = None;
    until("dilepas saat berpindah", || !is_down(F24.0)).await;
    assert_eq!(r.status.try_iter().filter(|s| matches!(s, Status::Connected { .. })).count(), 1, "sesinya sempat putus");
}

/// Di layar login hanya login yang tersimpan dan password permanen yang berlaku, dan tanpa file atau clipboard.
#[tokio::test(flavor = "multi_thread")]
async fn at_the_sign_in_screen_only_saved_logins_and_the_password_get_in() {
    let control = Control::new(String::new(), true, Default::default(), || {});
    for pass in [pin("123456"), pin(""), Pass::Ask, Pass::Saved] {
        let r = rig(Source::Synthetic(Duration::ZERO), control.clone(), pass, None).await;
        let e = tokio::time::timeout(Duration::from_secs(10), r.client).await.unwrap().unwrap().unwrap_err();
        assert_eq!(e.downcast_ref::<Refused>().map(|r| r.0.as_str()), Some(NOT_IN_YET), "{e:#}");
    }
    // Password permanen juga berlaku, tapi tidak bisa menyimpan login di sana.
    let t = Two::over(Source::Synthetic(Duration::ZERO), control.clone()).await;
    control.set_password(Some(rf_net::pair::stretch("rahasia kantor", t.host.endpoint.id().as_bytes()).unwrap()));
    assert!(!t.enter(Pass::Password { password: "rahasia kantor".into(), save: true }).await.unwrap().saved);
    t.gone().await;
    let secret = SecretKey::generate();
    control.save("PC Penguji", secret.public());
    let r = rig_as(secret, Source::Synthetic(Duration::ZERO), control, Pass::Saved).await;
    until("masuk dengan login tersimpan", || r.control.guest().is_some()).await;
    until("diberi tahu tanpa file dan clipboard", || r.status.try_iter().any(|s| matches!(s, Status::Access { input: true, files: false, clip: false, .. }))).await;
}

/// Alamat karangan, jadi tidak ada PC sungguhan yang terbangun.
const NOBODY: [u8; 6] = [2, 0, 0, 0, 0, 1];

/// PC lain hanya mau membangunkan untuk yang loginnya tersimpan, dan tamunya tidak terganggu.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_wakes_others_only_for_saved_logins() {
    let r = rig(Source::Synthetic(Duration::ZERO), host_with(true), pin("123456"), None).await;
    until("tamu tersambung", || r.control.guest().is_some()).await;
    let secret = SecretKey::generate();
    let other = Node::start(Options { secret: secret.clone(), host_name: None, mdns: false, bind: None, server: None, web: None }).await.unwrap();
    let host = r.host.clone().with_ip_addr(r.link.addr);
    assert!(crate::wake::ask(&other, host.clone(), &[NOBODY]).await.unwrap_err().to_string().contains(FORGOTTEN));
    r.control.save("PC LAIN", secret.public());
    crate::wake::ask(&other, host, &[NOBODY]).await.unwrap();
    assert_eq!(r.control.guest().unwrap().name, "PC Penguji", "tamunya tergusur");
    until("viewer tahu cara membangunkan host ini", || r.status.try_iter().any(|s| matches!(s, Status::Access { macs, .. } if macs == rf_net::wake::macs()))).await;
}

/// Terus dicoba selagi tidak menjawab, dan berhenti begitu ditolak.
#[tokio::test(flavor = "multi_thread")]
async fn a_sleeping_host_is_tried_again_until_it_answers() {
    let node = Arc::new(Node::start(Options { secret: SecretKey::generate(), host_name: None, mdns: false, bind: None, server: None, web: None }).await.unwrap());
    let tries = Arc::new(Mutex::new(0));
    let t = tries.clone();
    let join = move || { let t = t.clone(); async move { *t.lock().unwrap() += 1; if *t.lock().unwrap() < 2 { anyhow::bail!("tidak menjawab") } else { Ok(()) } } };
    crate::wake::until_awake(node.clone(), &Default::default(), vec![NOBODY], join).await.unwrap();
    assert_eq!(*tries.lock().unwrap(), 2);
    let e = crate::wake::until_awake(node, &Default::default(), vec![NOBODY], async || Err(Refused(FORGOTTEN.into()).into())).await.unwrap_err();
    assert_eq!(e.downcast_ref::<Refused>().unwrap().0, FORGOTTEN);
}

struct ReleaseF24;
impl Drop for ReleaseF24 {
    fn drop(&mut self) { Injector::new(rf_media::RECT::default()).apply(Input::Key { scancode: F24.1, extended: false, down: false }); }
}

/// Yang dibaca halaman admin.
async fn admin(at: std::net::SocketAddr) -> serde_json::Value {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut s, mut all) = (tokio::net::TcpStream::connect(at).await.unwrap(), String::new());
    s.write_all(b"GET /admin/data HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
    s.read_to_string(&mut all).await.unwrap();
    serde_json::from_str(all.split_once("\r\n\r\n").unwrap().1).unwrap()
}

/// LAN mati di tengah sesi: video harus lanjut lewat relay tanpa menyambung
/// ulang dan tanpa memasukkan PIN lagi. Server ikut tahu jalurnya, dan kapan selesai.
#[tokio::test(flavor = "multi_thread")]
async fn video_moves_to_the_relay_when_lan_dies() {
    let dir = std::env::temp_dir().join(format!("rf-uji-{}", SecretKey::generate().public().fmt_short()));
    let (port, page) = (free_port(), std::net::SocketAddr::from(([127, 0, 0, 1], free_port())));
    let server = rf_server::Server::start(rf_server::Config { listen: [127, 0, 0, 1].into(), port, public: "127.0.0.1".into(), behind: None, admin: Some(page), data: dir.clone() }).await.unwrap();
    let r = rig(Source::Synthetic(Duration::from_secs(60)), host_with(true), pin("123456"), Some(server.code.clone())).await;
    let route = |r: &Rig| r.status.try_iter().filter_map(|s| match s { Status::Live { route, .. } => Some(route), Status::Lost(e) => panic!("sesi terputus: {e}"), _ => None }).last();
    let frames = |r: &Rig| r.frames.try_iter().filter(|s| matches!(s, Show::Frame(_))).count();
    let t = Instant::now();
    while route(&r) != Some(Route::Lan) { assert!(t.elapsed() < Duration::from_secs(10), "tidak memakai LAN"); tokio::time::sleep(Duration::from_millis(250)).await; }
    tokio::time::sleep(Duration::from_secs(1)).await;
    // Ditunggu, bukan dihitung per detik: GPU dipakai beberapa tes sekaligus.
    let (t, mut seen) = (Instant::now(), 0);
    while seen <= 20 { seen += frames(&r); assert!(t.elapsed() < Duration::from_secs(10), "video hanya {seen} gambar"); tokio::time::sleep(Duration::from_millis(20)).await; }
    let _ = route(&r);
    let told = async |want: &[&str]| {
        let t = Instant::now();
        loop {
            let v = admin(page).await;
            let is: Vec<_> = v["sessions"].as_array().unwrap().iter().map(|s| s["route"].as_str().unwrap()).collect();
            if is == want { return v; }
            assert!(t.elapsed() < Duration::from_secs(15), "halaman admin menampilkan {v}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let me = rf_proto::msg::System::THIS.name();
    let v = told(&["LAN"]).await;
    assert_eq!((&v["sessions"][0]["from"], &v["sessions"][0]["on"], &v["apps"][0]), (&me.into(), &me.into(), &serde_json::json!([env!("CARGO_PKG_VERSION"), me, 1])));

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
    let v = told(&["Relay"]).await;
    assert!(v["sessions"][0]["secs"].as_u64().unwrap() >= 8, "lamanya dihitung ulang saat pindah jalur: {v}");
    drop(r.input);
    told(&[]).await;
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
    let r = rig(Source::Screen(0), host_with(true), pin("123456"), None).await;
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
