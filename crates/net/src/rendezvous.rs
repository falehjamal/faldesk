//! Mencari PC lewat ID 9 angka: di LAN dan di server sekaligus.
use crate::{Node, Peer, read_msg, write_msg};
use anyhow::{Context, Result, anyhow, bail};
use iroh::endpoint::Connection;
use iroh::{EndpointAddr, EndpointId};
use rf_proto::ID_ALPN;
use rf_proto::msg::{FromServer, ToServer};
use std::time::Duration;
use tokio::time::timeout;

/// Kenapa sebuah PC tidak ditemukan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing { Unknown, Offline, Busy, NoServer, NotHere }

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unknown => "ID tidak terdaftar",
            Self::Offline => "PC tujuan sedang offline",
            Self::Busy => "terlalu banyak pencarian, coba lagi sebentar",
            Self::NoServer => "server internet belum diatur",
            Self::NotHere => "tidak ada PC dengan nama itu",
        })
    }
}

impl std::error::Error for Missing {}

impl Node {
    async fn call_server(&self) -> Result<(Connection, String)> {
        let code = self.server.as_ref().ok_or(Missing::NoServer)?;
        let conn = timeout(Duration::from_secs(8), async { anyhow::Ok(self.endpoint.connect(code.addr().await?, ID_ALPN).await?) })
            .await.map_err(|_| anyhow!("server tidak menjawab"))??;
        Ok((conn, code.token.clone()))
    }

    /// Mendaftar ke server dan tetap terhubung supaya terlihat online.
    /// Baru kembali saat hubungan ke server terputus.
    pub async fn register(&self, on_id: impl FnOnce(u32)) -> Result<()> {
        let (conn, token) = self.call_server().await?;
        match ask(&conn, &ToServer::Register { token }).await? {
            FromServer::Registered { id } => on_id(id),
            other => bail!("server menolak pendaftaran: {other:?}"),
        }
        Err(conn.closed().await.into())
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

async fn ask(conn: &Connection, m: &ToServer) -> Result<FromServer> {
    let (mut tx, mut rx) = conn.open_bi().await?;
    write_msg(&mut tx, m).await?;
    tx.finish()?;
    timeout(Duration::from_secs(8), read_msg(&mut rx)).await.context("server diam")?
}
