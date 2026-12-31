//! Membangunkan PC yang tidur dengan "paket ajaib" di jaringan lokalnya. Kartu
//! jaringan PC itu tetap mendengarkan paket ini walau PC-nya tidur, tapi paketnya
//! tidak bisa melewati router, jadi pengirimnya harus di jaringan yang sama.
use anyhow::{Result, ensure};
use rf_proto::msg::Mac;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;

/// Sebanyak ini yang diumumkan dan diterima; PC biasa punya satu atau dua.
pub const MOST: usize = 4;

/// Kartu jaringan fisik PC ini yang sedang tersambung.
pub fn macs() -> Vec<Mac> {
    let real = netdev::get_interfaces().into_iter().filter(|i| i.is_oper_up() && !i.is_loopback() && i.is_physical() && !i.ipv4.is_empty());
    let mut all: Vec<Mac> = real.filter_map(|i| i.mac_addr).map(|m| m.octets()).filter(|m| *m != [0; 6]).collect();
    all.dedup();
    all.truncate(MOST);
    all
}

fn packet(mac: &Mac) -> Vec<u8> { [[0xff; 6].as_slice(), &mac.repeat(16)].concat() }

/// Ke semua jaringan lokal yang tersambung ke PC atau HP ini, tiga kali, karena
/// WiFi sering membuang siaran.
pub async fn send(macs: &[Mac]) -> Result<()> {
    ensure!(!macs.is_empty(), "alamat kartu jaringannya tidak diketahui");
    let packets: Vec<Vec<u8>> = macs.iter().take(MOST).map(packet).collect();
    let mut ways = vec![(Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST)];
    for n in netdev::get_interfaces().into_iter().filter(|i| i.is_up() && !i.is_loopback()).flat_map(|i| i.ipv4) { ways.extend([(n.addr(), n.broadcast()), (n.addr(), Ipv4Addr::BROADCAST)]); }
    let mut out = vec![];
    for (from, to) in ways { if let Ok(s) = UdpSocket::bind((from, 0)).await && s.set_broadcast(true).is_ok() { out.push((s, SocketAddr::from((to, 9)))); } }
    let mut sent = 0;
    for round in 0..3 {
        if round > 0 { tokio::time::sleep(Duration::from_millis(150)).await; }
        for (s, to) in &out { for p in &packets { sent += s.send_to(p, *to).await.is_ok() as usize; } }
    }
    ensure!(sent > 0, "tidak ada jaringan lokal");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packet_is_what_network_cards_expect() {
        let p = packet(&[1, 2, 3, 4, 5, 6]);
        assert_eq!((p.len(), &p[..6], &p[6..12], &p[96..]), (102, &[0xff; 6][..], &[1, 2, 3, 4, 5, 6][..], &[1, 2, 3, 4, 5, 6][..]));
    }

    /// Alamat karangan, jadi tidak ada PC sungguhan yang terbangun.
    #[tokio::test]
    async fn packets_leave_this_computer() {
        assert!(send(&[]).await.is_err());
        if !netdev::get_interfaces().iter().any(|i| i.is_up() && !i.is_loopback() && !i.ipv4.is_empty()) { return; }
        send(&[[2, 0, 0, 0, 0, 1]]).await.unwrap();
    }
}
