use bytes::Bytes;
use rf_net::{EndpointId, Node, Options, SecretKey, emulate::{HOST_BIND, Link, Spec, VIEWER_BIND}, path, read_msg, write_msg};
use rf_proto::msg::ToHost;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

async fn node(host: bool, mdns: bool) -> Node {
    let bind = (!mdns).then(|| if host { HOST_BIND } else { VIEWER_BIND }.parse().unwrap());
    Node::start(Options { secret: SecretKey::generate(), host_name: host.then(|| "PC Uji".into()), mdns, bind, server: None, web: None }).await.unwrap()
}

/// Pesan dan datagram harus lewat proxy, bukan jalur langsung diam-diam.
#[tokio::test(flavor = "multi_thread")]
async fn traffic_stays_on_the_emulated_link() {
    let (host, viewer) = (node(true, false).await, node(false, false).await);
    let link = Link::start(host.endpoint.bound_sockets()[0], Spec { delay_ms: 30, ..Default::default() }).unwrap();
    let ep = host.endpoint.clone();
    let server = tokio::spawn(async move {
        let conn = ep.accept().await.unwrap().await.unwrap();
        let (_s, mut r) = conn.accept_bi().await.unwrap();
        let m: ToHost = read_msg(&mut r).await.unwrap();
        conn.send_datagram(Bytes::from_static(b"halo")).unwrap();
        conn.closed().await;
        m
    });
    let addr = iroh::EndpointAddr::new(host.endpoint.id()).with_ip_addr(link.addr);
    let conn = viewer.connect(addr).await.unwrap();
    let (mut s, _r) = conn.open_bi().await.unwrap();
    write_msg(&mut s, &ToHost::RequestKeyframe).await.unwrap();
    assert_eq!(&conn.read_datagram().await.unwrap()[..], b"halo");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let p = path(&conn).unwrap();
    assert!(p.remote.contains(&link.addr.port().to_string()), "pindah jalur ke {}", p.remote);
    assert!((55..120).contains(&p.rtt.as_millis()), "rtt {:?}", p.rtt);
    conn.close(0u32.into(), b"");
    assert_eq!(server.await.unwrap(), ToHost::RequestKeyframe);
}

#[tokio::test(flavor = "multi_thread")]
async fn host_is_found_on_lan_without_any_server() {
    let (host, viewer) = (node(true, true).await, node(false, true).await);
    let t = Instant::now();
    let found = loop {
        let list = viewer.discover(Duration::from_secs(2)).await;
        if let Some(p) = list.into_iter().find(|p| p.addr.id == host.endpoint.id()) { break p; }
        assert!(t.elapsed() < Duration::from_secs(15), "host tidak ditemukan");
    };
    assert_eq!(found.name, "PC Uji");
    assert!(found.addr.ip_addrs().next().is_some());
}

async fn named(key: &SecretKey, name: &str, id: Option<u32>) -> Node {
    let n = Node::start(Options { secret: key.clone(), host_name: Some(name.into()), mdns: true, bind: None, server: None, web: None }).await.unwrap();
    n.announce(name, id).unwrap();
    n
}

/// Mencatat berapa dari `ids` yang tampil di daftar, setiap kali daftarnya berubah.
fn follow(viewer: &Arc<Node>, ids: Vec<EndpointId>) -> watch::Receiver<Vec<usize>> {
    let (tx, rx) = watch::channel(vec![0]);
    let v = viewer.clone();
    tokio::spawn(async move { v.watch_lan(|l| tx.send_modify(|h| h.push(l.iter().filter(|p| ids.contains(&p.addr.id)).count()))).await });
    rx
}

async fn shows(list: &mut watch::Receiver<Vec<usize>>, n: usize, within: u64) {
    let r = timeout(Duration::from_secs(within), list.wait_for(|h| h.last() == Some(&n))).await.is_ok();
    assert!(r, "daftar tidak pernah berisi {n} PC: {:?}", list.borrow());
}

/// PC yang sudah tampil di daftar harus bisa disambungkan dengan mengetik ID-nya.
#[tokio::test(flavor = "multi_thread")]
async fn a_pc_already_in_the_list_is_found_by_its_id() {
    let key = SecretKey::generate();
    let id = 100_000_000 + u32::from_le_bytes(key.to_bytes()[..4].try_into().unwrap()) % 899_999_999;
    let (_host, viewer) = (named(&key, "PC Teman", Some(id)).await, Arc::new(node(false, true).await));
    shows(&mut follow(&viewer, vec![key.public()]), 1, 15).await;
    let t = Instant::now();
    let p = viewer.find(id).await.expect("PC yang terlihat di daftar tidak ditemukan lewat ID-nya");
    assert_eq!(p.addr.id, key.public());
    assert!(t.elapsed() < Duration::from_secs(1), "perlu {:?}", t.elapsed());
}

/// Multicast di WiFi sering hilang beberapa detik. Itu tidak boleh membuat PC
/// yang masih terbuka hilang dari daftar.
#[tokio::test(flavor = "multi_thread")]
async fn a_few_silent_seconds_do_not_remove_a_pc() {
    let (key, viewer) = (SecretKey::generate(), Arc::new(node(false, true).await));
    let host = named(&key, "PC Teman", None).await;
    let mut list = follow(&viewer, vec![key.public()]);
    shows(&mut list, 1, 15).await;
    drop(host);
    sleep(Duration::from_secs(6)).await;
    let _host = named(&key, "PC Teman", None).await;
    sleep(Duration::from_secs(4)).await;
    let seen = list.borrow().clone();
    assert!(!seen[seen.iter().position(|n| *n == 1).unwrap()..].contains(&0), "PC berkedip di daftar: {seen:?}");
}

/// Setelah menyambung, PC tujuan yang sempat hilang harus kembali ke daftar.
#[tokio::test(flavor = "multi_thread")]
async fn a_pc_returns_to_the_list_after_a_connection() {
    let (key, viewer) = (SecretKey::generate(), Arc::new(node(false, true).await));
    let host = named(&key, "PC Teman", None).await;
    let mut list = follow(&viewer, vec![key.public()]);
    shows(&mut list, 1, 15).await;
    let ep = host.endpoint.clone();
    let accept = tokio::spawn(async move { if let Some(i) = ep.accept().await { let _ = i.await; } });
    let _ = timeout(Duration::from_secs(5), viewer.connect(key.public().into())).await.expect("tidak tersambung");
    accept.abort();
    host.endpoint.close().await;
    drop(host);
    sleep(Duration::from_secs(4)).await;
    let _host = named(&key, "PC Teman", None).await;
    sleep(Duration::from_secs(8)).await;
    assert_eq!(list.borrow().last(), Some(&1), "PC tidak kembali ke daftar: {:?}", list.borrow());
}

#[tokio::test(flavor = "multi_thread")]
async fn every_pc_on_a_busy_network_is_listed() {
    let keys: Vec<_> = (0..8).map(|_| SecretKey::generate()).collect();
    let mut hosts = vec![];
    for (n, k) in keys.iter().enumerate() { hosts.push(named(k, &format!("PC {n}"), None).await); }
    let viewer = Arc::new(node(false, true).await);
    let mut list = follow(&viewer, keys.iter().map(|k| k.public()).collect());
    shows(&mut list, 8, 15).await;
    sleep(Duration::from_secs(6)).await;
    assert!(list.borrow().is_sorted(), "daftar menyusut: {:?}", list.borrow());
}
