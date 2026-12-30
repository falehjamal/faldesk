use bytes::Bytes;
use rf_net::{Node, Options, SecretKey, emulate::{HOST_BIND, Link, Spec, VIEWER_BIND}, path, read_msg, write_msg};
use rf_proto::msg::ToHost;
use std::time::{Duration, Instant};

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
