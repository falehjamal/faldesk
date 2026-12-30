//! Koneksi QUIC terenkripsi antar PC. Di LAN tanpa server sama sekali (mDNS);
//! di internet lewat P2P atau relay, dengan bantuan server milik sendiri.
//! Semua jalur dicoba bersamaan dan `iroh` memakai yang terbaik.
mod cc;
pub mod emulate;
pub mod pair;
mod rendezvous;
mod server_code;

pub use rendezvous::Missing;
pub use server_code::ServerCode;

use anyhow::{Context, Result, anyhow};
use iroh::address_lookup::UserData;
use iroh::endpoint::{QuicTransportConfig, presets};
use iroh::{RelayMode, TransportAddr};
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use n0_future::StreamExt;
use rf_proto::msg;
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::time::Duration;

pub use iroh::endpoint::ConnectionError;
pub use iroh::{Endpoint, EndpointId, SecretKey};
pub use iroh::endpoint::{Connection, RecvStream, SendStream};
pub use iroh::EndpointAddr;
pub use iroh::tls::CaTlsConfig;

/// Longgar, karena antrean yang sesungguhnya dijaga pendek oleh `Pacer`.
const SEND_BUFFER: usize = 4 * 1024 * 1024;
const SERVICE: &str = "faldesk";

pub struct Options {
    pub secret: SecretKey,
    /// Nama yang diumumkan ke LAN. `None` untuk viewer: ia mencari, tidak menerima koneksi.
    pub host_name: Option<String>,
    pub mdns: bool,
    /// Hanya untuk pengujian: ikat ke satu alamat saja. Host di IPv6 dan viewer
    /// di IPv4 tidak punya jalur langsung, jadi semua data pasti lewat proxy.
    pub bind: Option<SocketAddr>,
    /// `None` berarti murni LAN.
    pub server: Option<ServerCode>,
    /// Hanya untuk pengujian: CA buatan sendiri di depan server.
    pub web: Option<CaTlsConfig>,
}

pub struct Node {
    pub endpoint: Endpoint,
    /// Bitrate target saat ini, dibaca pengatur kemacetan QUIC.
    pub target_bps: Arc<AtomicU32>,
    mdns: Option<MdnsAddressLookup>,
    server: Option<ServerCode>,
}

#[derive(Debug, Clone)]
pub struct Peer { pub name: String, pub id: Option<u32>, pub addr: EndpointAddr }

impl Peer {
    /// Label mDNS berisi `nama|id`; ID kosong bila host belum pernah online.
    fn from_mdns(info: &iroh::endpoint_info::EndpointInfo) -> Self {
        let label = info.user_data().map(|u| u.to_string()).unwrap_or_default();
        let (name, id) = label.rsplit_once('|').unwrap_or((&label, ""));
        Self { name: if name.is_empty() { "tanpa nama".into() } else { name.into() }, id: id.parse().ok(), addr: info.to_endpoint_addr() }
    }
}

fn label(name: &str, id: Option<u32>) -> Result<UserData> {
    let short: String = name.chars().filter(|c| *c != '|').take(60).collect();
    Ok(format!("{short}|{}", id.map(|i| i.to_string()).unwrap_or_default()).parse()?)
}

impl Node {
    pub async fn start(o: Options) -> Result<Self> {
        let target_bps = Arc::new(AtomicU32::new(2_000_000));
        // Jalur langsung yang diam segera ditinggalkan supaya sesi pindah ke relay;
        // koneksinya sendiri harus bertahan lebih lama dari itu. Tanpa relay
        // tidak ada tempat pindah, jadi keduanya sama.
        let (path_idle, conn_idle) = if o.server.is_some() { (2, 12) } else { (8, 8) };
        let transport = QuicTransportConfig::builder()
            .congestion_controller_factory(Arc::new(cc::MediaCcFactory(target_bps.clone())))
            .datagram_send_buffer_size(SEND_BUFFER)
            .datagram_receive_buffer_size(Some(SEND_BUFFER))
            .keep_alive_interval(Duration::from_secs(1))
            .default_path_keep_alive_interval(Duration::from_millis(500))
            .default_path_max_idle_timeout(Duration::from_secs(path_idle))
            .max_idle_timeout(Some(Duration::from_secs(conn_idle).try_into()?));

        let mut b = Endpoint::builder(presets::Minimal)
            .secret_key(o.secret)
            .transport_config(transport.build());
        b = match &o.server {
            Some(s) => b.relay_mode(RelayMode::Custom(s.relay_map()?)).ca_tls_config(o.web.map_or_else(|| s.tls(), |w| s.tls_trusting(w))),
            None => b.relay_mode(RelayMode::Disabled),
        };
        if let Some(name) = &o.host_name {
            b = b.alpns(vec![rf_proto::ALPN.to_vec()]).user_data_for_address_lookup(label(name, None)?);
        }
        if let Some(a) = o.bind { b = b.clear_ip_transports().bind_addr(a)?; }
        let endpoint = b.bind().await.context("membuka port UDP")?;
        let mdns = if o.mdns {
            let m = MdnsAddressLookup::builder().service_name(SERVICE).advertise(o.host_name.is_some())
                .build(endpoint.id()).map_err(|e| anyhow!("mDNS: {e}"))?;
            endpoint.address_lookup()?.add(m.clone());
            Some(m)
        } else { None };
        Ok(Self { endpoint, target_bps, mdns, server: o.server })
    }

    /// Memperbarui label di LAN setelah ID diketahui.
    pub fn announce(&self, name: &str, id: Option<u32>) -> Result<()> {
        self.endpoint.set_user_data_for_address_lookup(Some(label(name, id)?));
        Ok(())
    }

    /// Host di LAN yang terlihat dalam `wait`.
    pub async fn discover(&self, wait: Duration) -> Vec<Peer> {
        let mut found = BTreeMap::new();
        let _ = tokio::time::timeout(wait, self.wait_on_lan(|p| { found.insert(p.addr.id, p.clone()); false })).await;
        found.into_values().collect()
    }

    /// Melaporkan daftar host LAN setiap kali berubah. Tidak pernah selesai.
    pub async fn watch_lan(&self, mut on: impl FnMut(Vec<Peer>)) {
        let mut seen = BTreeMap::new();
        if let Some(mdns) = &self.mdns {
            let mut events = mdns.subscribe().await;
            while let Some(ev) = events.next().await {
                match ev {
                    DiscoveryEvent::Discovered { endpoint_info, .. } => { let p = Peer::from_mdns(&endpoint_info); seen.insert(p.addr.id, p); }
                    DiscoveryEvent::Expired { endpoint_id } => { seen.remove(&endpoint_id); }
                    _ => continue,
                }
                on(seen.values().cloned().collect());
            }
        }
        std::future::pending().await
    }

    /// Menunggu host LAN yang cocok; tidak pernah selesai bila tidak ada.
    async fn wait_on_lan(&self, mut pick: impl FnMut(&Peer) -> bool) -> Peer {
        if let Some(mdns) = &self.mdns {
            let mut events = mdns.subscribe().await;
            while let Some(ev) = events.next().await {
                if let DiscoveryEvent::Discovered { endpoint_info, .. } = ev {
                    let p = Peer::from_mdns(&endpoint_info);
                    if pick(&p) { return p; }
                }
            }
        }
        std::future::pending().await
    }

    pub async fn connect(&self, addr: EndpointAddr) -> Result<Connection> {
        Ok(self.endpoint.connect(addr, rf_proto::ALPN).await?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route { Lan, Direct, Relay }

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str(match self { Self::Lan => "LAN", Self::Direct => "P2P", Self::Relay => "Relay" }) }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Path { pub rtt: Duration, pub remote: String, pub route: Route }

/// Jalur yang sedang dipakai mengirim data.
pub fn path(conn: &Connection) -> Option<Path> {
    conn.paths().iter().find(|p| p.is_selected()).map(|p| {
        let route = match p.remote_addr() {
            TransportAddr::Ip(a) if is_local(a.ip()) => Route::Lan,
            TransportAddr::Ip(_) => Route::Direct,
            _ => Route::Relay,
        };
        Path { rtt: p.rtt(), remote: format!("{:?}", p.remote_addr()), route }
    })
}

fn is_local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => v.is_private() || v.is_loopback() || v.is_link_local(),
        IpAddr::V6(v) => v.is_loopback() || v.is_unique_local() || v.is_unicast_link_local(),
    }
}

pub async fn write_msg<T: Serialize>(s: &mut SendStream, m: &T) -> Result<()> {
    Ok(s.write_all(&msg::encode(m)?).await?)
}

pub async fn read_msg<T: DeserializeOwned>(r: &mut RecvStream) -> Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_le_bytes(len) as usize;
    anyhow::ensure!(len <= msg::MAX_MSG, "pesan terlalu besar: {len}");
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    Ok(msg::decode(&body)?)
}
