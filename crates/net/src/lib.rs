//! Koneksi QUIC terenkripsi antar PC. Di LAN tanpa server sama sekali (mDNS);
//! di internet lewat P2P atau relay, dengan bantuan server milik sendiri.
//! Semua jalur dicoba bersamaan dan `iroh` memakai yang terbaik.
mod cc;
pub mod emulate;
pub mod knock;
mod lan;
pub mod pair;
mod rendezvous;
pub mod wake;
mod server_code;

pub use cc::{Budget, Pool};
pub use rendezvous::{Live, Missing};
pub use rf_proto::msg::Route;
pub use server_code::ServerCode;

use anyhow::{Context, Result};
use iroh::address_lookup::UserData;
use iroh::endpoint::{ConnectOptions, QuicTransportConfig, presets};
use iroh::{RelayMode, TransportAddr};
use lan::Lan;
use rf_proto::msg;
use serde::{Serialize, de::DeserializeOwned};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use iroh::endpoint::ConnectionError;
pub use iroh::{Endpoint, EndpointId, SecretKey};
pub use iroh::endpoint::{Connection, RecvStream, SendStream};
pub use iroh::EndpointAddr;
pub use iroh::tls::CaTlsConfig;
/// Wajib dipanggil sebelum `Node::start`; Android hanya memberi tahu DNS dan jaringannya lewat Java.
#[cfg(target_os = "android")]
pub use iroh::dns::install_android_jni_context;

/// Longgar, karena antrean yang sesungguhnya dijaga pendek oleh `Pacer`.
const SEND_BUFFER: usize = 4 * 1024 * 1024;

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
    /// Jatah jaringan tiap sesi, dibaca pengatur kemacetan QUIC.
    pub budget: Arc<Pool>,
    lan: Option<Lan>,
    server: Option<ServerCode>,
    /// Alamat server yang terakhir ditemukan, untuk saat DNS sedang bermasalah.
    server_ips: Mutex<Vec<IpAddr>>,
    /// ID dan nama PC ini, untuk yang mencarinya lewat alamat IP.
    known_as: Mutex<(Option<u32>, String)>,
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
        let budget = Arc::<Pool>::default();
        // Jalur langsung yang diam segera ditinggalkan supaya sesi pindah ke relay;
        // koneksinya sendiri harus bertahan lebih lama dari itu. Tanpa relay
        // tidak ada tempat pindah, jadi keduanya sama.
        let (path_idle, conn_idle) = if o.server.is_some() { (2, 12) } else { (8, 8) };
        let transport = QuicTransportConfig::builder()
            .congestion_controller_factory(Arc::new(cc::MediaCcFactory(budget.clone())))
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
        let known_as = Mutex::new((None, o.host_name.clone().unwrap_or_default()));
        if let Some(name) = &o.host_name {
            b = b.alpns(vec![rf_proto::ALPN_ENTER.to_vec(), rf_proto::ALPN.to_vec()]).user_data_for_address_lookup(label(name, None)?);
        }
        if let Some(a) = o.bind { b = b.clear_ip_transports().bind_addr(a)?; }
        let endpoint = b.bind().await.context("membuka port UDP")?;
        let lan = if o.mdns {
            let l = Lan::start(endpoint.id(), o.host_name.is_some());
            endpoint.address_lookup()?.add(l.clone());
            Some(l)
        } else { None };
        Ok(Self { endpoint, budget, lan, server: o.server, server_ips: Mutex::default(), known_as })
    }

    /// Memperbarui label di LAN setelah ID diketahui.
    pub fn announce(&self, name: &str, id: Option<u32>) -> Result<()> {
        self.endpoint.set_user_data_for_address_lookup(Some(label(name, id)?));
        *self.known_as.lock().unwrap() = (id, name.into());
        Ok(())
    }

    /// Host di LAN yang terlihat setelah `wait`.
    pub async fn discover(&self, wait: Duration) -> Vec<Peer> {
        tokio::time::sleep(wait).await;
        self.lan.as_ref().map(Lan::peers).unwrap_or_default()
    }

    /// Melaporkan daftar host LAN sekarang dan setiap kali berubah. Tidak pernah selesai.
    pub async fn watch_lan(&self, mut on: impl FnMut(Vec<Peer>)) {
        match &self.lan { Some(l) => l.until(|peers| { on(peers); None }).await, None => std::future::pending().await }
    }

    /// Menunggu host LAN yang cocok; tidak pernah selesai bila tidak ada.
    async fn wait_on_lan(&self, pick: impl Fn(&Peer) -> bool) -> Peer {
        match &self.lan { Some(l) => l.until(|peers| peers.into_iter().find(|p| pick(p))).await, None => std::future::pending().await }
    }

    pub async fn connect(&self, addr: EndpointAddr) -> Result<Connection> {
        let both = ConnectOptions::new().with_additional_alpns(vec![rf_proto::ALPN.to_vec()]);
        Ok(self.endpoint.connect_with_opts(addr, rf_proto::ALPN_ENTER, both).await?.await?)
    }
}

/// Host mengenal `ToHost::Enter`; versi lama hanya menerima PIN.
pub fn can_enter(conn: &Connection) -> bool { conn.alpn() == rf_proto::ALPN_ENTER }

#[derive(Debug, Clone, PartialEq)]
pub struct Path { pub rtt: Duration, pub remote: TransportAddr, pub route: Route }

/// Menghentikan tugas latar begitu pemiliknya selesai.
pub struct AbortOnDrop(pub tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop { fn drop(&mut self) { self.0.abort(); } }

/// Untuk mengambil berkas dari situs biasa, dengan daftar CA bawaan sendiri di
/// semua sistem.
pub fn https() -> Result<reqwest::Client> {
    let tls = CaTlsConfig::embedded().client_config(iroh_relay::tls::default_provider())?;
    Ok(reqwest::Client::builder().tls_backend_preconfigured(tls).https_only(!cfg!(debug_assertions)).connect_timeout(Duration::from_secs(15)).user_agent("FalDesk").build()?)
}

/// Jalur yang sedang dipakai mengirim data.
pub fn path(conn: &Connection) -> Option<Path> {
    conn.paths().iter().find(|p| p.is_selected()).map(|p| {
        let route = match p.remote_addr() {
            TransportAddr::Ip(a) if is_local(a.ip()) => Route::Lan,
            TransportAddr::Ip(_) => Route::Direct,
            _ => Route::Relay,
        };
        Path { rtt: p.rtt(), remote: p.remote_addr().clone(), route }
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
