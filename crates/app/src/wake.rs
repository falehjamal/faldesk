//! Membangunkan PC tujuan yang tidur, dari jaringan ini dan lewat PC lain yang
//! loginnya tersimpan, yang mungkin satu jaringan dengannya.
use crate::store::{Prefs, Recent};
use crate::viewer::Refused;
use crate::words::{WOKEN, WONT_WAKE};
use anyhow::{Context, Result, ensure};
use rf_net::{AbortOnDrop, EndpointAddr, Node, can_enter, read_msg, wake, write_msg};
use rf_proto::id;
use rf_proto::msg::{Mac, ToHost, ToViewer};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

/// Bangun dari hibernasi dan menyambung lagi ke WiFi bisa selama ini.
const PATIENCE: Duration = Duration::from_secs(90);
const AGAIN: Duration = Duration::from_secs(5);

/// Pantas dibangunkan: PC-nya tidak menjawab, bukan menolak.
pub fn worth_it(e: &anyhow::Error) -> bool { !e.is::<Refused>() }

/// Mengulang `join` sambil membangunkan `macs`, sampai berhasil, ditolak, atau terlalu lama.
pub async fn until_awake<J: Future<Output = Result<()>>>(node: Arc<Node>, prefs: &Prefs, macs: Vec<Mac>, mut join: impl FnMut() -> J) -> Result<()> {
    let others: Vec<Recent> = prefs.recent.iter().filter(|r| r.key.is_some() && r.macs != macs).cloned().collect();
    tracing::info!("membangunkan PC tujuan, juga lewat {} PC lain", others.len());
    let _nudging = AbortOnDrop(tokio::spawn(async move {
        loop {
            if let Err(e) = wake::send(&macs).await { tracing::debug!("paket bangun: {e:#}"); }
            let mut asked = JoinSet::new();
            for o in others.clone() {
                let (n, m) = (node.clone(), macs.clone());
                asked.spawn(async move { let r = timeout(Duration::from_secs(12), through(&n, &o, &m)).await; tracing::debug!("lewat {}: {r:?}", o.label); });
            }
            asked.join_all().await;
            sleep(AGAIN).await;
        }
    }));
    let end = Instant::now() + PATIENCE;
    loop {
        sleep(Duration::from_secs(2)).await;
        match join().await {
            Err(e) if worth_it(&e) => if Instant::now() > end { return Err(Refused(WONT_WAKE.into()).into()); },
            r => return r,
        }
    }
}

/// Meminta PC lain yang menyala membangunkannya di jaringan sana.
async fn through(node: &Node, other: &Recent, macs: &[Mac]) -> Result<()> {
    let key = other.key.context("tanpa login")?;
    let addr = match id::parse(&other.target) { Some(n) => node.find(n).await?.addr, None => EndpointAddr::new(key) };
    ensure!(addr.id == key, "PC lain memakai ID ini");
    ask(node, addr, macs).await
}

pub(crate) async fn ask(node: &Node, addr: EndpointAddr, macs: &[Mac]) -> Result<()> {
    let conn = node.connect(addr).await?;
    let r = async {
        ensure!(can_enter(&conn), "versi lama");
        let (mut tx, mut rx) = conn.open_bi().await?;
        write_msg(&mut tx, &ToHost::Wake { macs: macs.to_vec() }).await?;
        match read_msg(&mut rx).await? { ToViewer::Rejected { reason } if reason == WOKEN => Ok(()), m => anyhow::bail!("ditolak: {m:?}") }
    }.await;
    conn.close(0u32.into(), b"selesai");
    r
}
