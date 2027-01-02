//! Mencari PC lewat ID 9 angka: di LAN dan di server sekaligus.
use crate::{Node, Peer, ServerCode, read_msg, write_msg};
use anyhow::{Context, Result, bail};
use iroh::endpoint::Connection;
use iroh::{EndpointAddr, EndpointId, Watcher};
use rf_proto::ID_ALPN;
use rf_proto::msg::{FromServer, Route, Session, System, ToServer};
use std::net::IpAddr;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

/// Kenapa sebuah PC tidak ditemukan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing { Unknown, Offline, Busy, NoServer, NoNet, NotHere, /** Tidak ada yang menjawab di alamat IP itu. */ Silent }

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unknown => "ID tidak terdaftar",
            Self::Offline => "PC tujuan sedang offline",
            Self::Busy => "terlalu banyak pencarian, coba lagi sebentar",
            Self::NoServer => "server internet belum diatur",
            Self::NoNet => "server internet tidak terjangkau",
            Self::NotHere => "tidak ada PC dengan nama itu",
            Self::Silent => "tidak ada FalDesk yang menjawab di alamat itu",
        })
    }
}

impl std::error::Error for Missing {}

/// Sesi yang sedang berjalan di PC ini, untuk dihitung server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Live { pub since: Instant, pub from: System, pub route: Route }

impl Node {
    async fn call_server(&self) -> Result<(Connection, String)> {
        let code = self.server.as_ref().ok_or(Missing::NoServer)?;
        let call = async { anyhow::Ok(self.endpoint.connect(code.addr(&self.server_ips(code).await)?, ID_ALPN).await?) };
        let conn = timeout(Duration::from_secs(8), call).await.context("server tidak menjawab").flatten().context(Missing::NoNet)?;
        Ok((conn, code.token.clone()))
    }

    /// DNS bawaan router rumahan kadang tidak menjawab. Karena itu ditanyakan
    /// juga lewat DNS milik `iroh`, yang punya cadangan publik, dan alamat yang
    /// pernah ditemukan tetap diingat.
    async fn server_ips(&self, code: &ServerCode) -> Vec<IpAddr> {
        let host = code.host.trim_matches(['[', ']']);
        let system = async { tokio::net::lookup_host((host, code.id_port())).await.ok().map(|l| l.map(|a| a.ip()).collect::<Vec<_>>()) };
        let ours = async { self.endpoint.dns_resolver().ok()?.lookup_ipv4_ipv6(host, Duration::from_secs(3)).await.ok().map(|l| l.collect::<Vec<_>>()) };
        let either = async {
            tokio::pin!(system, ours);
            tokio::select! {
                r = &mut system => match r { Some(ips) => Some(ips), None => ours.await },
                r = &mut ours => match r { Some(ips) => Some(ips), None => system.await },
            }
        };
        let found = timeout(Duration::from_secs(4), either).await.ok().flatten().filter(|ips| !ips.is_empty());
        let mut known = self.server_ips.lock().unwrap();
        if let Some(ips) = found { *known = ips; }
        known.clone()
    }

    /// Mendaftar ke server dan tetap terhubung supaya terlihat online.
    /// Baru kembali saat hubungan ke server atau relay-nya terputus. `sessions`
    /// dilaporkan tiap kali berubah.
    pub async fn register(&self, sessions: watch::Receiver<Option<Live>>, on_id: impl FnOnce(u32)) -> Result<()> {
        // PC lain selalu mulai lewat relay. Tanpa itu PC ini terdaftar tapi tidak
        // bisa dihubungi, jadi lebih baik tidak mengaku online.
        timeout(Duration::from_secs(10), self.endpoint.online()).await.context("relay tidak menjawab").context(Missing::NoNet)?;
        let (conn, token) = self.call_server().await?;
        let reports = match ask(&conn, &ToServer::Register { token, system: System::THIS, version: env!("CARGO_PKG_VERSION").into() }).await? {
            FromServer::Registered { id, reports } => { on_id(id); reports }
            other => bail!("server menolak pendaftaran: {other:?}"),
        };
        tokio::select! {
            e = conn.closed() => Err(e.into()),
            never = report(&conn, sessions), if reports => match never {},
            _ = self.relay_lost() => { conn.close(0u32.into(), b""); bail!("hubungan ke relay terputus") }
        }
    }

    /// Selesai bila relay putus dan tidak pulih sendiri dalam beberapa detik.
    async fn relay_lost(&self) {
        let mut relay = self.endpoint.home_relay_status();
        loop {
            while relay.get().iter().any(|r| r.is_connected()) { if relay.updated().await.is_err() { std::future::pending::<()>().await; } }
            if timeout(Duration::from_secs(8), self.endpoint.online()).await.is_err() { return; }
        }
    }

    async fn lookup(&self, id: u32) -> Result<Peer> {
        let (conn, token) = self.call_server().await?;
        let reply = ask(&conn, &ToServer::Lookup { token, id }).await;
        conn.close(0u32.into(), b"");
        match reply? {
            FromServer::Found { endpoint, online: true } => {
                let relay = self.server.as_ref().context("server hilang")?.relay_url()?;
                let addr = EndpointAddr::new(EndpointId::from_bytes(&endpoint)?).with_relay_url(relay);
                Ok(Peer { name: rf_proto::id::show(id), id: Some(id), addr })
            }
            FromServer::Found { .. } => bail!(Missing::Offline),
            FromServer::NotFound => bail!(Missing::Unknown),
            FromServer::Busy => bail!(Missing::Busy),
            other => bail!("jawaban server tak terduga: {other:?}"),
        }
    }

    /// Yang tercepat menang. Bila server gagal atau tidak ada internet, LAN
    /// tetap diberi waktu, jadi ID yang sama bekerja sepenuhnya offline.
    pub async fn find(&self, id: u32) -> Result<Peer> {
        let lan = self.wait_on_lan(|p| p.id == Some(id));
        let net = self.lookup(id);
        tokio::pin!(lan, net);
        tokio::select! {
            p = &mut lan => Ok(p),
            r = &mut net => match r {
                Ok(p) => Ok(p),
                Err(e) => timeout(Duration::from_secs(4), lan).await.map_err(|_| e.context("tidak ada di LAN")),
            },
        }
    }
}

/// Laporan yang gagal tidak boleh memutus pendaftaran, jadi hanya diulang.
async fn report(conn: &Connection, mut sessions: watch::Receiver<Option<Live>>) -> std::convert::Infallible {
    let mut told = None;
    loop {
        let now = *sessions.borrow_and_update();
        if now != told {
            let s = now.map(|l| Session { secs: l.since.elapsed().as_secs() as u32, from: l.from, route: l.route });
            if let Err(e) = ask(conn, &ToServer::Session(s)).await { tracing::debug!("laporan sesi: {e:#}"); sleep(Duration::from_secs(5)).await; continue; }
            told = now;
        }
        if sessions.changed().await.is_err() { std::future::pending::<()>().await; }
    }
}

async fn ask(conn: &Connection, m: &ToServer) -> Result<FromServer> {
    let (mut tx, mut rx) = conn.open_bi().await?;
    write_msg(&mut tx, m).await?;
    tx.finish()?;
    timeout(Duration::from_secs(8), read_msg(&mut rx)).await.context("server diam")?
}
