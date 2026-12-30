//! Server sungguhan di PC ini. Host di IPv6 dan viewer di IPv4 tidak punya
//! jalur langsung, sama seperti dua PC di balik NAT yang tidak bisa ditembus.
use rf_net::emulate::{HOST_BIND, Link, Spec, VIEWER_BIND, free_port};
use rf_net::{CaTlsConfig, Connection, Node, Options, Route, SecretKey, ServerCode, path};
use rf_server::{Config, Server};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use tokio::time::{sleep, timeout};

struct Dir(PathBuf);
impl Dir { fn new() -> Self { Self(std::env::temp_dir().join(format!("rf-uji-{}", SecretKey::generate().public().fmt_short()))) } }
impl Drop for Dir { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

async fn server(dir: &Dir) -> Server {
    Server::start(Config { listen: "127.0.0.1".parse().unwrap(), port: free_port(), public: "127.0.0.1".into(), behind: None, data: dir.0.clone() }).await.unwrap()
}

async fn node(secret: SecretKey, bind: Option<&str>, host: bool, code: &ServerCode) -> Node { node_trusting(secret, bind, host, code, None).await }

async fn node_trusting(secret: SecretKey, bind: Option<&str>, host: bool, code: &ServerCode, web: Option<CaTlsConfig>) -> Node {
    Node::start(Options { secret, host_name: host.then(|| "PC Uji".into()), mdns: false, bind: bind.map(|b| b.parse().unwrap()), server: Some(code.clone()), web }).await.unwrap()
}

/// Mendaftar di latar belakang dan memantulkan semua datagram.
async fn host(n: Node) -> (u32, tokio::task::JoinHandle<()>) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let t = tokio::spawn(async move {
        let echo = async {
            while let Some(i) = n.endpoint.accept().await {
                let Ok(c) = i.await else { continue };
                tokio::spawn(async move { while let Ok(d) = c.read_datagram().await { let _ = c.send_datagram(d); } });
            }
        };
        tokio::select! { _ = echo => {}, r = n.register(|id| { let _ = tx.send(id); }) => println!("pendaftaran berakhir: {r:?}") }
    });
    (timeout(Duration::from_secs(10), rx).await.expect("pendaftaran terlalu lama").unwrap(), t)
}

/// Bolak-balik terus; mengembalikan jeda terlama tanpa balasan.
async fn pingpong(c: &Connection, during: Duration) -> Duration {
    let (start, mut last, mut worst) = (Instant::now(), Instant::now(), Duration::ZERO);
    while start.elapsed() < during {
        let _ = c.send_datagram(vec![7u8; 200].into());
        if timeout(Duration::from_millis(20), c.read_datagram()).await.is_ok_and(|r| r.is_ok()) {
            worst = worst.max(last.elapsed());
            last = Instant::now();
        }
    }
    worst.max(last.elapsed())
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_by_id_and_connects_through_the_relay() {
    let d = Dir::new();
    let s = server(&d).await;
    let (id, task) = host(node(SecretKey::generate(), Some(HOST_BIND), true, &s.code).await).await;
    let v = node(SecretKey::generate(), Some(VIEWER_BIND), false, &s.code).await;
    let t = Instant::now();
    let c = v.connect(v.find(id).await.unwrap().addr).await.unwrap();
    println!("ID ditemukan dan tersambung dalam {:?}", t.elapsed());
    let gap = pingpong(&c, Duration::from_secs(1)).await;
    assert!(gap < Duration::from_millis(500), "jeda {gap:?}");
    assert_eq!(path(&c).unwrap().route, Route::Relay);

    let e = v.find(if id == 999_999_999 { id - 1 } else { id + 1 }).await.unwrap_err();
    assert!(format!("{e:#}").contains("tidak terdaftar"), "{e:#}");
    task.abort();
    let _ = task.await;
    // Host mati mendadak: server menyadarinya dari koneksi yang diam.
    let t = Instant::now();
    let e = loop {
        match v.find(id).await { Err(e) => break e, Ok(_) => sleep(Duration::from_secs(1)).await }
        assert!(t.elapsed() < Duration::from_secs(20), "host mati masih dianggap online");
    };
    assert!(format!("{e:#}").contains("offline"), "{e:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_is_replaced_by_a_direct_path_when_possible() {
    let d = Dir::new();
    let s = server(&d).await;
    let (id, _task) = host(node(SecretKey::generate(), None, true, &s.code).await).await;
    let v = node(SecretKey::generate(), None, false, &s.code).await;
    let c = v.connect(v.find(id).await.unwrap().addr).await.unwrap();
    let t = Instant::now();
    while path(&c).is_none_or(|p| p.route == Route::Relay) {
        assert!(t.elapsed() < Duration::from_secs(10), "tetap lewat relay");
        pingpong(&c, Duration::from_millis(20)).await;
    }
    println!("jalur langsung dipakai setelah {:?}: {:?}", t.elapsed(), path(&c).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn session_moves_to_the_relay_when_the_direct_path_dies() {
    let d = Dir::new();
    let s = server(&d).await;
    let h = node(SecretKey::generate(), Some(HOST_BIND), true, &s.code).await;
    let link = Link::start(h.endpoint.bound_sockets()[0], Spec { delay_ms: 5, ..Default::default() }).unwrap();
    // Diumumkan host seperti alamat aslinya. Tanpa ini, alamat proxy hanya dicoba
    // saat handshake, dan tidak lagi bila relay kebetulan lebih dulu.
    h.endpoint.add_external_addr(link.addr).await;
    let (id, _task) = host(h).await;
    let v = node(SecretKey::generate(), Some(VIEWER_BIND), false, &s.code).await;
    let c = v.connect(v.find(id).await.unwrap().addr).await.unwrap();
    let t = Instant::now();
    while path(&c).is_none_or(|p| p.route != Route::Lan) {
        assert!(t.elapsed() < Duration::from_secs(10), "tidak pernah memakai jalur langsung");
        pingpong(&c, Duration::from_millis(20)).await;
    }
    // Jalur cadangan disiapkan di latar belakang sesaat setelah tersambung.
    pingpong(&c, Duration::from_secs(2)).await;
    assert!(c.paths().iter().any(|p| p.is_relay()), "relay cadangan tidak disiapkan");
    link.down.store(true, Relaxed);
    let gap = pingpong(&c, Duration::from_secs(8)).await;
    println!("jalur langsung mati: jeda {gap:?}, sekarang {:?}", path(&c));
    assert!(c.close_reason().is_none(), "sesi terputus");
    assert_eq!(path(&c).unwrap().route, Route::Relay);
    assert!(gap < Duration::from_secs(4), "jeda {gap:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn id_survives_restart_and_wrong_codes_are_refused() {
    let d = Dir::new();
    let s = server(&d).await;
    let (key, code) = (SecretKey::generate(), s.code.clone());
    let (id, task) = host(node(key.clone(), None, true, &code).await).await;
    task.abort();
    s.stop().await;
    let s = server(&d).await;
    assert_eq!((s.code.id, &s.code.token), (code.id, &code.token), "kode server berubah setelah restart");
    assert_eq!(host(node(key, None, true, &s.code).await).await.0, id, "ID berubah setelah restart");

    let fake = ServerCode { id: SecretKey::generate().public(), ..s.code.clone() };
    let stranger = ServerCode { token: "salah".into(), ..s.code.clone() };
    let (a, b) = (node(SecretKey::generate(), None, false, &fake).await, node(SecretKey::generate(), None, false, &stranger).await);
    let (a, b) = tokio::join!(a.find(id), b.find(id));
    assert!(a.is_err(), "server dengan kunci lain diterima");
    assert!(format!("{:#}", b.unwrap_err()).contains("BadToken"));
}

/// PC tujuan hanya bisa dihubungi lewat relay-nya. Bila itu mati, ia tidak boleh
/// mengaku online, walaupun pendaftaran ID lewat UDP berhasil.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_without_its_relay_is_not_online() {
    let d = Dir::new();
    // nginx mati: UDP terbuka, tapi tidak ada yang menjawab TCP.
    let behind = SocketAddr::from(([127, 0, 0, 1], free_port()));
    let s = Server::start(Config { listen: "127.0.0.1".parse().unwrap(), port: free_port(), public: "127.0.0.1".into(), behind: Some(behind), data: d.0.clone() }).await.unwrap();
    let h = node(SecretKey::generate(), None, true, &s.code).await;
    let mut said = None;
    let r = timeout(Duration::from_secs(20), h.register(|id| said = Some(id))).await;
    assert!(said.is_none(), "mengaku online tanpa relay");
    assert!(r.is_ok_and(|r| r.is_err()), "kegagalannya tidak dilaporkan");
}

struct Nginx(std::process::Child, PathBuf, PathBuf);
impl Nginx {
    /// Memakai `packaging/server/nginx.conf` apa adanya; yang diganti hanya port
    /// dan sertifikat, yang di server sungguhan diisi certbot.
    fn start(exe: &std::path::Path, dir: &std::path::Path, port: u16, behind: SocketAddr) -> (Self, CaTlsConfig) {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap().self_signed(&key).unwrap();
        for d in ["logs", "temp"] { std::fs::create_dir_all(dir.join(d)).unwrap(); }
        std::fs::write(dir.join("cert.pem"), cert.pem()).unwrap();
        std::fs::write(dir.join("key.pem"), key.serialize_pem()).unwrap();
        let at = dir.to_str().unwrap().replace('\\', "/");
        let site = include_str!("../../../packaging/server/nginx.conf")
            .replace("listen 80;", &format!("listen 127.0.0.1:{port} ssl;\n    ssl_certificate {at}/cert.pem;\n    ssl_certificate_key {at}/key.pem;"))
            .replace("__DOMAIN__", "localhost").replace("127.0.0.1:3340", &behind.to_string()).replace("/var/www/faldesk", &at);
        std::fs::write(dir.join("index.html"), "halaman unduh").unwrap();
        std::fs::write(dir.join("uji.conf"), format!("daemon off;\npid {at}/nginx.pid;\nerror_log {at}/logs/error.log;\nevents {{}}\nhttp {{\naccess_log off;\nclient_body_temp_path {at}/temp/a;\nproxy_temp_path {at}/temp/b;\nfastcgi_temp_path {at}/temp/c;\nuwsgi_temp_path {at}/temp/d;\nscgi_temp_path {at}/temp/e;\n{site}\n}}\n")).unwrap();
        let child = std::process::Command::new(exe).arg("-p").arg(dir).arg("-c").arg(dir.join("uji.conf")).spawn().unwrap();
        (Self(child, exe.into(), dir.into()), CaTlsConfig::custom_roots([cert.der().clone()]))
    }
}
impl Drop for Nginx {
    fn drop(&mut self) {
        // Lewat nginx sendiri, supaya proses pekerjanya ikut berhenti.
        let _ = std::process::Command::new(&self.1).arg("-p").arg(&self.2).arg("-c").arg(self.2.join("uji.conf")).args(["-s", "stop"]).status();
        let _ = self.0.wait();
    }
}

/// Susunan di server sungguhan: nginx memegang TCP dengan sertifikat domain,
/// UDP langsung ke faldesk-server. Butuh nginx: `RF_NGINX=/usr/sbin/nginx`.
#[tokio::test(flavor = "multi_thread")]
async fn works_behind_nginx() {
    let Some(exe) = std::env::var_os("RF_NGINX").map(PathBuf::from) else { return println!("RF_NGINX tidak diisi, dilewati") };
    let d = Dir::new();
    std::fs::create_dir_all(&d.0).unwrap();
    let (port, behind) = (free_port(), SocketAddr::from(([127, 0, 0, 1], free_port())));
    let s = Server::start(Config { listen: "127.0.0.1".parse().unwrap(), port, public: "localhost".into(), behind: Some(behind), data: d.0.join("data") }).await.unwrap();
    let (_nginx, ca) = Nginx::start(&exe, &d.0, port, behind);
    sleep(Duration::from_millis(500)).await;
    let (id, _task) = host(node_trusting(SecretKey::generate(), Some(HOST_BIND), true, &s.code, Some(ca.clone())).await).await;
    let v = node_trusting(SecretKey::generate(), Some(VIEWER_BIND), false, &s.code, Some(ca)).await;
    let c = v.connect(v.find(id).await.unwrap().addr).await.unwrap();
    let gap = pingpong(&c, Duration::from_secs(3)).await;
    assert_eq!(path(&c).unwrap().route, Route::Relay);
    println!("lewat nginx: jeda {gap:?}, bolak-balik {:?}", path(&c).unwrap().rtt);
    assert!(gap < Duration::from_millis(500), "jeda {gap:?}");

    // Sertifikat yang tidak dikenal CA publik ditolak, jadi relay tidak terpakai.
    let w = node(SecretKey::generate(), Some(VIEWER_BIND), false, &s.code).await;
    assert!(timeout(Duration::from_secs(5), w.endpoint.online()).await.is_err(), "sertifikat palsu diterima");
}
