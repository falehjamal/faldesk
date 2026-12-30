//! Menemukan PC lain di jaringan lokal lewat mDNS, tanpa server.
//!
//! Daftarnya disimpan di satu tempat, jadi yang baru bertanya langsung mendapat
//! semua PC yang sudah terlihat, dan tidak ada kabar yang bisa terlewat.
use crate::Peer;
use data_encoding::BASE32_NOPAD;
use iroh::address_lookup::{AddressLookup, EndpointData, EndpointInfo, Error, Item, UserData};
use iroh::{EndpointId, RelayUrl, TransportAddr};
use n0_future::{boxed::BoxStream, stream};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};
use swarm_discovery::Discoverer;
use tokio::sync::{mpsc, watch};
use tokio::time::{interval, sleep, timeout_at};

const SERVICE: &str = "faldesk";
/// Setiap PC ditanya dan menjawab sekali per detik.
const CADENCE: Duration = Duration::from_secs(1);
/// Jauh di atas jumlah PC yang wajar, supaya semuanya menjawab setiap kali.
const ANSWERS_PER_SEC: f32 = 50.0;
/// Multicast di WiFi biasa hilang beberapa detik, misalnya saat kartu WiFi
/// menghemat daya. PC baru dianggap pergi setelah diam selama ini.
const KEEP: Duration = Duration::from_secs(15);
const RESOLVE: Duration = Duration::from_secs(10);
/// Nama isian TXT; sama dengan yang dipakai versi 0.1.0.
const LABEL: &str = "user-data";
const RELAY: &str = "relay";

/// PC yang terlihat, dan kapan terakhir terdengar.
#[derive(Debug, Default)]
struct Table(BTreeMap<EndpointId, (EndpointInfo, Instant)>);

impl Table {
    /// `true` bila ada yang berubah selain waktunya.
    fn hear(&mut self, info: EndpointInfo, now: Instant) -> bool {
        self.0.insert(info.endpoint_id, (info.clone(), now)).is_none_or(|(old, _)| old != info)
    }

    fn expire(&mut self, now: Instant) -> bool {
        let before = self.0.len();
        self.0.retain(|_, (_, at)| now.saturating_duration_since(*at) < KEEP);
        before != self.0.len()
    }

    fn peers(&self) -> Vec<Peer> { self.0.values().map(|(i, _)| Peer::from_mdns(i)).collect() }
}

/// Yang diumumkan PC ini, dan kartu jaringan yang dipakai.
#[derive(Debug, Default, Clone, PartialEq)]
struct Mine { addrs: BTreeSet<SocketAddr>, relay: Option<RelayUrl>, label: Option<UserData>, cards: BTreeSet<Ipv4Addr> }

#[derive(Debug, Clone)]
pub(crate) struct Lan { advertise: bool, mine: Arc<watch::Sender<Mine>>, seen: watch::Receiver<Table> }

impl Lan {
    /// Berhenti sendiri setelah semua salinannya dilepas.
    pub fn start(me: EndpointId, advertise: bool) -> Self {
        let (mine, changes) = watch::channel(Mine::default());
        let (table, seen) = watch::channel(Table::default());
        tokio::spawn(run(me, changes, table));
        Self { advertise, mine: Arc::new(mine), seen }
    }

    pub fn peers(&self) -> Vec<Peer> { self.seen.borrow().peers() }

    /// Menunjukkan daftar yang sekarang, lalu setiap perubahannya, sampai `pick`
    /// menemukan yang dicari.
    pub async fn until<T>(&self, mut pick: impl FnMut(Vec<Peer>) -> Option<T>) -> T {
        let mut seen = self.seen.clone();
        loop {
            let now = seen.borrow_and_update().peers();
            if let Some(t) = pick(now) { return t; }
            if seen.changed().await.is_err() { std::future::pending::<()>().await; }
        }
    }
}

impl AddressLookup for Lan {
    /// Dipanggil `iroh` setiap kali alamat PC ini berubah, misalnya pindah WiFi.
    fn publish(&self, data: &EndpointData) {
        let v4 = data.ip_addrs().filter_map(|a| match a { SocketAddr::V4(a) if !a.ip().is_loopback() => Some(*a.ip()), _ => None });
        // Alamat publik di router ikut terdaftar; yang bukan milik PC ini gagal dibuka.
        let mut new = Mine { cards: v4.filter(|ip| UdpSocket::bind((*ip, 0)).is_ok()).collect(), ..Default::default() };
        if self.advertise { (new.addrs, new.relay, new.label) = (data.ip_addrs().copied().collect(), data.relay_urls().next().cloned(), data.user_data().cloned()); }
        self.mine.send_if_modified(|old| { let changed = *old != new; *old = new; changed });
    }

    fn resolve(&self, id: EndpointId) -> Option<BoxStream<Result<Item, Error>>> {
        let end = tokio::time::Instant::now() + RESOLVE;
        Some(Box::pin(stream::unfold((self.seen.clone(), None), move |(mut seen, last)| async move {
            loop {
                let now = seen.borrow_and_update().0.get(&id).map(|(i, _)| i.clone());
                if let Some(info) = now.clone().filter(|_| now != last) { return Some((Ok(Item::new(info, "mdns", None)), (seen, now))); }
                timeout_at(end, seen.changed()).await.ok()?.ok()?;
            }
        })))
    }
}

async fn run(me: EndpointId, mut changes: watch::Receiver<Mine>, table: watch::Sender<Table>) {
    let mut tick = interval(Duration::from_secs(1));
    loop {
        // Dimulai baru setiap kali alamat berubah, supaya mengikuti kartu
        // jaringan yang sedang dipakai.
        let mine = changes.borrow_and_update().clone();
        let (tx, mut heard) = mpsc::unbounded_channel();
        let running = announce(me, &mine, tx).spawn(&tokio::runtime::Handle::current());
        if let Err(e) = &running { tracing::warn!("pencarian di jaringan lokal gagal dimulai: {e}"); }
        loop {
            tokio::select! {
                r = changes.changed() => { if r.is_err() { return; } break; }
                info = heard.recv() => match info {
                    Some(info) => { table.send_if_modified(|t| t.hear(info, Instant::now())); }
                    // Gagal dimulai, atau berhenti karena kartu jaringannya dicabut.
                    None => { sleep(Duration::from_secs(3)).await; break; }
                },
                _ = tick.tick() => { table.send_if_modified(|t| t.expire(Instant::now())); }
            }
        }
    }
}

fn announce(me: EndpointId, mine: &Mine, heard: mpsc::UnboundedSender<EndpointInfo>) -> Discoverer {
    let name = |id: EndpointId| BASE32_NOPAD.encode(id.as_bytes()).to_ascii_lowercase();
    // Tanpa daftar kartu, Windows memilih satu sendiri, dan itu bisa saja kartu
    // VPN atau mesin virtual.
    let mut d = Discoverer::new(SERVICE.into(), name(me)).with_cadence(CADENCE).with_response_rate(ANSWERS_PER_SEC)
        .with_multicast_interfaces_v4(mine.cards.iter().copied().collect())
        .with_callback(move |id, peer| {
            let Ok(id) = id.parse::<EndpointId>() else { return };
            // Kabar "pergi" dari pustaka diabaikan: ia menyerah setelah dua detik.
            if id == me || peer.is_expiry() { return; }
            let text = |key| peer.txt_attribute(key).flatten();
            let mut data = EndpointData::new(peer.addrs().iter().map(|(ip, port)| TransportAddr::Ip((*ip, *port).into())).collect());
            if let Some(url) = text(RELAY).and_then(|t| t.parse().ok()) { data.add_relay_url(url); }
            data.set_user_data(text(LABEL).and_then(|t| t.parse().ok()));
            let _ = heard.send(EndpointInfo::from_parts(id, data));
        });
    if mine.addrs.is_empty() { return d; }
    for a in &mine.addrs { d = d.with_addrs(a.port(), [a.ip()]); }
    let texts = [(RELAY, mine.relay.as_ref().map(|r| r.to_string())), (LABEL, mine.label.as_ref().map(|l| l.to_string()))];
    // Isian yang melebihi batas mDNS dilewati, bukan menggagalkan semuanya.
    let texts = texts.into_iter().filter_map(|(k, v)| v.filter(|v| k.len() + v.len() <= 254).map(|v| (k.to_string(), Some(v))));
    d.with_txt_attributes(texts).expect("panjangnya sudah diperiksa")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pc_leaves_the_list_only_after_a_long_silence() {
        let id = iroh::SecretKey::generate().public();
        let at = |port| EndpointInfo::from_parts(id, EndpointData::new(vec![TransportAddr::Ip(([192, 168, 1, 8], port).into())]));
        let (mut t, start) = (Table::default(), Instant::now());
        assert!(t.hear(at(1), start));
        assert!(!t.hear(at(1), start + Duration::from_secs(1)), "kabar yang sama tidak perlu digambar ulang");
        assert!(!t.expire(start + Duration::from_secs(12)), "beberapa detik diam itu biasa");
        assert!(t.hear(at(2), start + Duration::from_secs(12)), "alamat baru harus dipakai");
        assert_eq!(t.peers()[0].addr.ip_addrs().next().unwrap().port(), 2);
        assert!(!t.expire(start + Duration::from_secs(20)));
        assert!(t.expire(start + Duration::from_secs(12) + KEEP), "PC yang ditutup harus hilang");
        assert!(t.peers().is_empty());
    }
}
