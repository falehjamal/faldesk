//! Server internet FalDesk: relay cadangan dan pencarian ID 9 angka.
//! Tidak bisa melihat layar maupun PIN; semuanya terenkripsi antar PC.
mod admin;

use admin::Tally;
use anyhow::{Context, Result, anyhow};
use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, EndpointId, RelayMode, SecretKey, TransportAddr};
use iroh_relay::server::{self as relay, Access, AccessControl, CertConfig, ClientRateLimit, ClientRequest, QuicConfig, RelayConfig, TlsConfig};
use rf_net::{AbortOnDrop, ServerCode, read_msg, write_msg};
use rf_proto::ID_ALPN;
use rf_proto::id;
use rf_proto::msg::{FromServer, Session, System, ToServer};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Config {
    pub listen: IpAddr,
    /// TCP dan UDP di port ini, serta UDP di port berikutnya.
    pub port: u16,
    /// IP atau domain yang dihubungi aplikasi.
    pub public: String,
    /// Diisi bila nginx yang memegang TCP di `port`: relay dibuka tanpa TLS di
    /// alamat ini, dan nginx meneruskannya. UDP tetap dibuka langsung.
    pub behind: Option<SocketAddr>,
    /// Halaman admin dibuka di alamat ini. Tidak meminta kata sandi, jadi hanya
    /// boleh alamat lokal yang dijaga nginx.
    pub admin: Option<SocketAddr>,
    pub data: PathBuf,
}

/// Batas tiap klien relay, supaya satu sesi tidak menghabiskan server. 25 Mbps.
const RELAY_BYTES_PER_SEC: u32 = 25_000_000 / 8;

pub struct Server { pub code: ServerCode, endpoint: Endpoint, book: Arc<Book>, _relay: relay::Server, _tasks: Vec<AbortOnDrop> }

impl Server {
    pub async fn start(c: Config) -> Result<Self> {
        std::fs::create_dir_all(&c.data).with_context(|| format!("membuat {}", c.data.display()))?;
        let (key, token) = identity(&c.data.join("server.key"))?;
        let code = ServerCode { host: c.public, port: c.port, id: key.public(), token };
        let at = |port| SocketAddr::new(c.listen, port);

        let mut cfg = RelayConfig::new(c.behind.unwrap_or((Ipv4Addr::LOCALHOST, 0).into()));
        if c.behind.is_none() { cfg.tls = Some(TlsConfig::new(at(c.port), CertConfig::Manual { server_config: tls(&key)? })); }
        cfg.access = Arc::new(Token(code.token.clone()));
        let mut limit = ClientRateLimit::new(NonZeroU32::new(RELAY_BYTES_PER_SEC).context("batas nol")?);
        limit.max_burst_bytes = NonZeroU32::new(RELAY_BYTES_PER_SEC / 4);
        cfg.limits.client_rx = Some(limit);
        let mut all = relay::ServerConfig::default();
        all.relay = Some(cfg);
        let mut quic = QuicConfig::new(at(c.port));
        quic.server_config = Some(tls(&key)?);
        all.quic = Some(quic);
        let relay = relay::Server::spawn(all).await.with_context(|| format!("membuka port {}", c.port))?;

        // Server ikut terhubung ke relay-nya sendiri, supaya pencarian ID tetap
        // bisa dari jaringan yang memblokir UDP.
        let near = if c.listen.is_unspecified() { IpAddr::V4(Ipv4Addr::LOCALHOST) } else { c.listen };
        let own = ServerCode { host: near.to_string(), ..code.clone() };
        let own_relay = match c.behind {
            Some(a) => iroh::RelayConfig::new(format!("http://{a}").parse()?, None).with_auth_token(code.token.clone()).into(),
            None => own.relay_map()?,
        };
        let endpoint = Endpoint::builder(presets::Minimal).secret_key(key).alpns(vec![ID_ALPN.to_vec()])
            .relay_mode(RelayMode::Custom(own_relay)).ca_tls_config(own.tls())
            .clear_ip_transports().bind_addr(at(code.id_port()))?
            .bind().await.with_context(|| format!("membuka port {}", code.id_port()))?;
        let book = Arc::new(Book::open(&c.data, code.token.clone())?);
        let (ep, b) = (endpoint.clone(), book.clone());
        let mut tasks = vec![AbortOnDrop(tokio::spawn(async move {
            while let Some(incoming) = ep.accept().await {
                let book = b.clone();
                tokio::spawn(async move { if let Ok(conn) = incoming.await { let _ = book.serve(conn).await; } });
            }
        }))];
        tasks.push(AbortOnDrop(tokio::spawn(admin::keep_time(book.clone()))));
        // Halaman admin tidak boleh ikut mematikan relay dan pencarian ID.
        if let Some(a) = c.admin {
            match tokio::net::TcpListener::bind(a).await {
                Ok(l) => tasks.push(AbortOnDrop(tokio::spawn(admin::serve(l, book.clone())))),
                Err(e) => tracing::warn!("halaman admin tidak bisa dibuka di {a}: {e}"),
            }
        }
        Ok(Self { code, endpoint, book, _relay: relay, _tasks: tasks })
    }

    pub async fn stop(self) {
        self.book.keep();
        self.endpoint.close().await;
        let _ = self._relay.shutdown().await;
    }
}

/// Kunci server dan token aplikasi. Harus tetap sama selamanya: keduanya ada di
/// kode server yang sudah terpasang di semua aplikasi.
fn identity(file: &Path) -> Result<(SecretKey, String)> {
    let raw = match std::fs::read(file) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut token = [0u8; 12];
            getrandom::fill(&mut token).map_err(|e| anyhow!("sumber acak: {e}"))?;
            let b = [&SecretKey::generate().to_bytes()[..], &token].concat();
            write_private(file, &b)?;
            b
        }
        Err(e) => return Err(e).with_context(|| format!("membaca {}", file.display())),
    };
    let (key, token) = raw.split_first_chunk::<32>().filter(|(_, t)| t.len() == 12).with_context(|| format!("{} rusak", file.display()))?;
    Ok((SecretKey::from_bytes(key), token.iter().map(|b| format!("{b:02x}")).collect()))
}

fn write_private(file: &Path, data: &[u8]) -> Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(file)?.write_all(data).with_context(|| format!("menulis {}", file.display()))
}

/// Sertifikat yang ditandatangani kunci identitas server; lihat `ServerCode::tls`.
fn tls(key: &SecretKey) -> Result<rustls::ServerConfig> {
    // PKCS#8 v1 untuk Ed25519 (RFC 8410): awalan tetap lalu 32 byte kunci.
    let der = [&[0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20][..], &key.to_bytes()].concat();
    let der = PrivatePkcs8KeyDer::from(der);
    let pair = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&der, &rcgen::PKCS_ED25519)?;
    let cert = rcgen::CertificateParams::new(vec!["faldesk".to_string()])?.self_signed(&pair)?;
    let provider = iroh_relay::tls::default_provider();
    Ok(rustls::ServerConfig::builder_with_provider(provider).with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth().with_single_cert(vec![cert.der().clone()], PrivateKeyDer::Pkcs8(der))?)
}

/// Hanya aplikasi yang memegang kode server yang boleh memakai relay.
#[derive(Debug)]
struct Token(String);
impl AccessControl for Token {
    async fn on_connect(&self, r: &ClientRequest) -> Access {
        if r.auth_token().as_deref() == Some(&self.0) { Access::Allow } else { Access::Deny { reason: Some("kode server salah".into()) } }
    }
}

/// Buku ID: pasangan ID dan identitas PC, disimpan permanen di berkas teks.
struct Book { file: PathBuf, tally: PathBuf, token: String, state: Mutex<State> }

#[derive(Default)]
struct State { by_id: HashMap<u32, EndpointId>, by_pc: HashMap<EndpointId, u32>, online: HashMap<EndpointId, Online>, hits: HashMap<(Option<IpAddr>, bool), (Instant, u32)>, tally: Tally }

/// PC yang sedang terhubung. `conns` dihitung, karena saat menyambung ulang
/// koneksi lama dan baru bisa ada bersamaan. Hanya di RAM, tidak pernah disimpan.
struct Online { conns: u32, system: System, version: String, session: Option<(Instant, Session)> }

impl Book {
    fn open(dir: &Path, token: String) -> Result<Self> {
        let (file, tally) = (dir.join("ids.txt"), dir.join("angka.txt"));
        let mut s = State { tally: Tally::open(&tally), ..Default::default() };
        for line in std::fs::read_to_string(&file).unwrap_or_default().lines() {
            // Baris terakhir bisa terpotong bila server mati saat menulis.
            let Some((Ok(id), Ok(pc))) = line.split_once(' ').map(|(a, b)| (a.parse(), b.parse())) else { tracing::warn!("baris rusak di {}", file.display()); continue };
            s.by_id.insert(id, pc);
            s.by_pc.insert(pc, id);
        }
        Ok(Self { file, tally, token, state: Mutex::new(s) })
    }

    async fn serve(&self, conn: Connection) -> Result<()> {
        let who = conn.remote_id();
        let mut present = None;
        loop {
            let (mut tx, mut rx) = conn.accept_bi().await?;
            let ask = tokio::time::timeout(Duration::from_secs(5), read_msg(&mut rx)).await??;
            let from = conn.paths().iter().find_map(|p| match p.remote_addr() { TransportAddr::Ip(a) => Some(a.ip()), _ => None });
            let reply = match ask {
                ToServer::Register { token, .. } | ToServer::Lookup { token, .. } if token != self.token => FromServer::BadToken,
                ToServer::Register { system, version, .. } => match self.id_for(who, from)? {
                    Some(id) => { present.get_or_insert_with(|| Present::new(self, who, system, version)); FromServer::Registered { id, reports: true } }
                    None => FromServer::Busy,
                },
                ToServer::Lookup { id, .. } => self.lookup(id, who, from),
                ToServer::Session(_) if present.is_none() => FromServer::BadToken,
                ToServer::Session(s) => {
                    let began = |s: Session| Some((Instant::now().checked_sub(Duration::from_secs(s.secs.into()))?, s));
                    if let Some(o) = self.state.lock().unwrap().online.get_mut(&who) { o.session = s.and_then(began); }
                    FromServer::Noted
                }
            };
            write_msg(&mut tx, &reply).await?;
            tx.finish()?;
        }
    }

    fn id_for(&self, who: EndpointId, from: Option<IpAddr>) -> Result<Option<u32>> {
        let mut s = self.state.lock().unwrap();
        if let Some(id) = s.by_pc.get(&who) { return Ok(Some(*id)); }
        if !s.allow((from, true), 10) { return Ok(None); }
        let id = loop {
            let mut b = [0u8; 4];
            getrandom::fill(&mut b).map_err(|e| anyhow!("sumber acak: {e}"))?;
            let id = id::MIN + u32::from_le_bytes(b) % (id::MAX - id::MIN + 1);
            if !s.by_id.contains_key(&id) { break id; }
        };
        // Ke disk dulu: ID yang sudah diberitahukan ke orang tidak boleh berubah.
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.file)?;
        f.write_all(format!("{id} {who}\n").as_bytes())?;
        f.sync_data()?;
        s.by_id.insert(id, who);
        s.by_pc.insert(who, id);
        Ok(Some(id))
    }

    fn lookup(&self, id: u32, who: EndpointId, from: Option<IpAddr>) -> FromServer {
        let mut s = self.state.lock().unwrap();
        // Mencegah orang memindai semua ID. Lewat relay alamatnya tidak terlihat,
        // jadi jatahnya dipakai bersama dan dibuat lebih longgar.
        if !s.allow((from, false), if from.is_some() { 30 } else { 300 }) { return FromServer::Busy; }
        let Some(pc) = s.by_id.get(&id).copied() else { return FromServer::NotFound };
        s.tally.tried(who, id);
        FromServer::Found { endpoint: *pc.as_bytes(), online: s.online.contains_key(&pc) }
    }
}

impl State {
    /// Alamat yang sudah lewat jatah waktunya tidak perlu diingat.
    fn forget(&mut self) { self.hits.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(60)); }

    fn allow(&mut self, who: (Option<IpAddr>, bool), per_minute: u32) -> bool {
        let now = Instant::now();
        if self.hits.len() > 50_000 { self.forget(); }
        let h = self.hits.entry(who).or_insert((now, 0));
        if now - h.0 >= Duration::from_secs(60) { *h = (now, 0); }
        h.1 += 1;
        h.1 <= per_minute
    }
}

/// Host dianggap online selama koneksinya ada.
struct Present<'a> { book: &'a Book, who: EndpointId }
impl<'a> Present<'a> {
    fn new(book: &'a Book, who: EndpointId, system: System, version: String) -> Self {
        // Siapa pun yang memegang kode server bisa mengirim apa saja di sini.
        let version = if version.len() <= 12 && version.bytes().all(|b| b.is_ascii_digit() || b == b'.') { version } else { String::new() };
        let mut s = book.state.lock().unwrap();
        let conns = s.online.get(&who).map_or(0, |o| o.conns) + 1;
        s.online.insert(who, Online { conns, system, version, session: None });
        drop(s);
        Self { book, who }
    }
}
impl Drop for Present<'_> {
    fn drop(&mut self) {
        let mut s = self.book.state.lock().unwrap();
        if let Some(o) = s.online.get_mut(&self.who) { o.conns -= 1; if o.conns == 0 { s.online.remove(&self.who); } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanning_ids_is_throttled_per_address() {
        let mut s = State::default();
        let (a, b) = ((Some(IpAddr::from([1, 1, 1, 1])), false), (Some(IpAddr::from([2, 2, 2, 2])), false));
        assert_eq!((0..100).filter(|_| s.allow(a, 30)).count(), 30);
        assert!(s.allow(b, 30));
    }
}
