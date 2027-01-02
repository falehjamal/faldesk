//! Menemukan PC lewat alamat IP-nya, untuk jaringan yang tidak meneruskan mDNS
//! seperti VPN. Host menjawab siapa dirinya di satu port UDP yang tetap; sambungannya
//! sendiri tetap QUIC, dan jawaban palsu gagal di PIN atau login tersimpan.
use crate::{Missing, Node, Peer};
use anyhow::{Result, ensure};
use iroh::{EndpointAddr, EndpointId};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::{sleep, timeout};

/// Tidak boleh berubah antar versi.
const PORT: u16 = 47_470;
const ASK: &[u8] = b"faldesk?1";
const ANSWER: &[u8] = b"faldesk!1";
/// Pertanyaan selalu lebih panjang dari jawabannya, supaya port ini tidak bisa dipakai membanjiri orang lain.
const ASK_LEN: usize = 256;

/// Alamat yang diketik orang, misalnya `10.8.0.5`.
pub fn parse(typed: &str) -> Option<Ipv4Addr> { typed.trim().parse().ok().filter(|a: &Ipv4Addr| !a.is_unspecified() && !a.is_broadcast() && !a.is_multicast()) }

fn answer(id: EndpointId, port: u16, number: Option<u32>, name: &str) -> Vec<u8> {
    let mut b = [ANSWER, id.as_bytes(), &port.to_le_bytes(), &number.unwrap_or(0).to_le_bytes()].concat();
    b.extend(name.chars().take(40).collect::<String>().bytes());
    b
}

fn read(b: &[u8], from: Ipv4Addr) -> Option<Peer> {
    let (key, b) = b.strip_prefix(ANSWER)?.split_first_chunk::<32>()?;
    let (port, b) = b.split_first_chunk::<2>()?;
    let (number, name) = b.split_first_chunk::<4>()?;
    let (number, name) = (u32::from_le_bytes(*number), String::from_utf8_lossy(name));
    let addr = EndpointAddr::new(EndpointId::from_bytes(key).ok()?).with_ip_addr((from, u16::from_le_bytes(*port)).into());
    Some(Peer { name: if name.trim().is_empty() { from.to_string() } else { name.into() }, id: Some(number).filter(|n| *n > 0), addr })
}

impl Node {
    /// Menjawab yang mencari PC ini lewat alamat IP. Tidak pernah selesai.
    pub async fn answer_knocks(&self) { self.answer_at(PORT).await }

    async fn answer_at(&self, port: u16) {
        loop {
            // Portnya bisa sedang dipegang FalDesk pengguna lain di PC ini.
            match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).await {
                Ok(s) => if let Err(e) = self.answering(&s).await { tracing::debug!("menjawab lewat IP: {e:#}"); },
                Err(e) => tracing::debug!("port {port}: {e}"),
            }
            sleep(Duration::from_secs(10)).await;
        }
    }

    async fn answering(&self, s: &UdpSocket) -> Result<()> {
        let mut b = [0; ASK_LEN];
        loop {
            let (n, from) = match s.recv_from(&mut b).await {
                Ok(r) => r,
                // Windows melaporkan jawaban yang ditolak penerimanya di sini.
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
                // Pertanyaan yang kepanjangan bukan dari FalDesk.
                Err(e) if cfg!(windows) && e.raw_os_error() == Some(10040) => continue,
                Err(e) => return Err(e.into()),
            };
            if n < ASK_LEN || !b.starts_with(ASK) { continue; }
            let Some(mine) = self.endpoint.bound_sockets().into_iter().find(SocketAddr::is_ipv4) else { continue };
            let (number, name) = self.known_as.lock().unwrap().clone();
            let _ = s.send_to(&answer(self.endpoint.id(), mine.port(), number, &name), from).await;
        }
    }

    /// PC di alamat ini.
    pub async fn find_at(&self, ip: Ipv4Addr) -> Result<Peer> { self.find_on(ip, PORT).await }

    async fn find_on(&self, ip: Ipv4Addr, port: u16) -> Result<Peer> {
        let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
        let (mut ask, mut b) = (ASK.to_vec(), [0; 256]);
        ask.resize(ASK_LEN, 0);
        // Yang pertama sering hilang, misalnya selagi terowongan VPN-nya baru dibangunkan.
        for wait in [300, 700, 1000, 2000] {
            let sent = s.send_to(&ask, (ip, port)).await;
            let heard = timeout(Duration::from_millis(wait), async {
                loop {
                    match s.recv_from(&mut b).await {
                        Ok((n, from)) if from.ip() == ip => if let Some(p) = read(&b[..n], ip) { return p; },
                        Ok(_) => {}
                        Err(_) => sleep(Duration::from_millis(50)).await,
                    }
                }
            }).await;
            if let Ok(mut p) = heard {
                // Bila jalur langsungnya ditutup, sesinya tetap bisa lewat relay.
                if let Some(s) = self.server.as_ref().filter(|_| p.id.is_some()) { p.addr = p.addr.with_relay_url(s.relay_url()?); }
                return Ok(p);
            }
            ensure!(sent.is_ok() || wait < 2000, Missing::Silent);
        }
        Err(Missing::Silent.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Options, emulate::free_port};
    use iroh::SecretKey;

    #[test]
    fn only_real_addresses_are_read_as_one() {
        for s in ["10.8.0.5", " 192.168.1.10 ", "100.101.102.103"] { assert!(parse(s).is_some(), "{s}"); }
        for s in ["123 456 789", "123.456.789", "PC-KASIR", "0.0.0.0", "255.255.255.255", "224.0.0.251", "10.8.0", ""] { assert!(parse(s).is_none(), "{s}"); }
    }

    #[test]
    fn answers_are_shorter_than_questions_and_garbage_is_ignored() {
        let (id, ip) = (SecretKey::generate().public(), Ipv4Addr::new(10, 8, 0, 5));
        let b = answer(id, 5000, Some(123_456_789), &"é".repeat(200));
        assert!(b.len() < ASK_LEN);
        let p = read(&b, ip).unwrap();
        assert_eq!((p.addr.id, p.id, p.addr.ip_addrs().next().copied()), (id, Some(123_456_789), Some(SocketAddr::from((ip, 5000)))));
        assert_eq!(read(&answer(id, 1, None, " "), ip).unwrap().name, "10.8.0.5");
        for bad in [&b[..40], b"faldesk!1", b"", b"lain"] { assert!(read(bad, ip).is_none()); }
    }

    /// Tanpa mDNS dan tanpa server, seperti dua PC di satu VPN.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pc_is_found_and_reached_by_its_address() {
        let node = async |name: Option<&str>| Node::start(Options { secret: SecretKey::generate(), host_name: name.map(Into::into), mdns: false, bind: None, server: None, web: None }).await.unwrap();
        let (h, v, port) = (std::sync::Arc::new(node(Some("PC Kantor")).await), node(None).await, free_port());
        h.announce("PC Kantor", Some(123_456_789)).unwrap();
        let (a, b) = (h.clone(), h.clone());
        tokio::spawn(async move { a.answer_at(port).await });
        tokio::spawn(async move { while let Some(i) = b.endpoint.accept().await { if let Ok(c) = i.await { c.closed().await; } } });
        let p = v.find_on(Ipv4Addr::LOCALHOST, port).await.unwrap();
        assert_eq!((p.name.as_str(), p.id, p.addr.id), ("PC Kantor", Some(123_456_789), h.endpoint.id()));
        let c = timeout(Duration::from_secs(5), v.connect(p.addr)).await.expect("tidak tersambung").unwrap();
        assert_eq!(c.remote_id(), h.endpoint.id());
        let e = v.find_on(Ipv4Addr::LOCALHOST, free_port()).await.unwrap_err();
        assert_eq!(e.downcast_ref::<Missing>(), Some(&Missing::Silent));
    }
}
