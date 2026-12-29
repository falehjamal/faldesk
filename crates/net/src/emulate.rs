//! Proxy UDP lokal yang meniru jaringan buruk: bandwidth, antrean, delay, loss.
//! Memakai thread biasa karena timer tokio di Windows terlalu kasar.
use socket2::{Domain, Socket, Type};
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default)]
pub struct Spec {
    pub loss_pct: f32,
    /// Delay satu arah.
    pub delay_ms: u64,
    /// Batas arah host ke viewer; 0 berarti tanpa batas.
    pub kbps: u32,
}

/// Antrean router sebelum paket dibuang, khas WiFi/router rumahan.
const QUEUE: Duration = Duration::from_millis(250);

pub struct Link {
    /// Alamat yang harus dihubungi viewer.
    pub addr: SocketAddr,
    /// `true` memutus koneksi total di kedua arah.
    pub down: Arc<AtomicBool>,
    pub bytes_down: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl Link {
    pub fn start(host: SocketAddr, spec: Spec) -> io::Result<Self> {
        let (front, back) = (socket("127.0.0.1:0")?, socket(if host.is_ipv6() { "[::1]:0" } else { "127.0.0.1:0" })?);
        let link = Self { addr: front.local_addr()?, down: Default::default(), bytes_down: Default::default(), stop: Default::default() };
        let viewer = Arc::new(Mutex::new(None));
        let seen = viewer.clone();
        link.pump(front.try_clone()?, back.try_clone()?, Spec { kbps: 0, ..spec }, None, move |from| { *seen.lock().unwrap() = Some(from); Some(host) });
        link.pump(back, front, spec, Some(link.bytes_down.clone()), move |_| *viewer.lock().unwrap());
        Ok(link)
    }

    fn pump(&self, rx: UdpSocket, tx: UdpSocket, spec: Spec, count: Option<Arc<AtomicU64>>,
            route: impl Fn(SocketAddr) -> Option<SocketAddr> + Send + 'static) {
        let (stop, down) = (self.stop.clone(), self.down.clone());
        let (queue, due) = mpsc::channel::<(Instant, SocketAddr, Vec<u8>)>();
        thread::spawn(move || {
            for (at, to, data) in due {
                if let Some(d) = at.checked_duration_since(Instant::now()) { thread::sleep(d); }
                let _ = tx.send_to(&data, to);
            }
        });
        thread::spawn(move || {
            let (mut buf, mut free, mut seed) = (vec![0u8; 65536], Instant::now(), 0x2545_F491_4F6C_DD1Du64);
            while !stop.load(Relaxed) {
                // Timeout, atau ICMP "port tertutup" yang dilaporkan Windows sebagai error.
                let Ok((n, from)) = rx.recv_from(&mut buf) else { continue };
                let Some(to) = route(from) else { continue };
                seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17;
                if down.load(Relaxed) || (seed % 100_000) as f32 / 1000.0 < spec.loss_pct { continue; }
                let now = Instant::now();
                free = free.max(now);
                if spec.kbps > 0 {
                    if free - now > QUEUE { continue; }
                    free += Duration::from_secs_f64(n as f64 * 8.0 / (spec.kbps as f64 * 1000.0));
                }
                if let Some(c) = &count { c.fetch_add(n as u64, Relaxed); }
                if queue.send((free + Duration::from_millis(spec.delay_ms), to, buf[..n].to_vec())).is_err() { break; }
            }
        });
    }
}

impl Drop for Link { fn drop(&mut self) { self.stop.store(true, Relaxed); } }

/// Port untuk server uji: `p` (TCP, UDP) dan `p + 1` (UDP) dijamin kosong, dan
/// tidak diberikan ke tes lain yang berjalan bersamaan.
pub fn free_port() -> u16 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let p = 20_000 + ((std::process::id() as u64 * 40 + NEXT.fetch_add(2, Relaxed)) % 29_000) as u16;
        let udp = |p: u16| UdpSocket::bind(("127.0.0.1", p)).is_ok();
        if std::net::TcpListener::bind(("127.0.0.1", p)).is_ok() && udp(p) && udp(p + 1) { return p; }
    }
}

/// Ujung host dan viewer dari proxy; lihat `Options::bind`.
pub const HOST_BIND: &str = "[::1]:0";
pub const VIEWER_BIND: &str = "127.0.0.1:0";

fn socket(addr: &str) -> io::Result<UdpSocket> {
    let addr: SocketAddr = addr.parse().map_err(io::Error::other)?;
    let s = Socket::new(Domain::for_address(addr), Type::DGRAM, None)?;
    s.set_recv_buffer_size(4 << 20)?;
    s.set_send_buffer_size(4 << 20)?;
    s.bind(&addr.into())?;
    s.set_read_timeout(Some(Duration::from_millis(100)))?;
    Ok(s.into())
}
