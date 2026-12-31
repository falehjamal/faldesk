//! Halaman admin: berapa PC yang online dan berapa yang sedang diremote.
//! Tidak meminta kata sandi; itu tugas nginx di depannya. ID disamarkan di sini,
//! sebelum keluar dari server, dan yang disimpan ke disk hanya jumlahnya.
use crate::Book;
use iroh::EndpointId;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt::Write;
use std::io::{Error, ErrorKind};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};

/// Jarak antar titik di grafik, dan lama yang diingat.
const STEP: Duration = Duration::from_secs(600);
const DAY: u64 = 24 * 3600;
/// Pencarian yang diulang dalam waktu ini tetap satu percobaan: membangunkan PC
/// mencari ID yang sama setiap beberapa detik.
const SAME_TRY: Duration = Duration::from_secs(120);

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
/// Hari berganti pukul 00.00 WIB, apa pun zona waktu servernya.
fn day(t: u64) -> u64 { (t + 7 * 3600) / DAY }

/// Hitungan yang bertahan saat server dimulai ulang.
#[derive(Default)]
pub struct Tally { day: u64, tries: u32, recent: HashMap<(EndpointId, u32), Instant>, chart: VecDeque<(u64, u32)> }

impl Tally {
    pub fn open(file: &Path) -> Self {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let mut pairs = text.lines().filter_map(|l| { let (a, b) = l.split_once(' ')?; Some((a.parse::<u64>().ok()?, b.parse::<u32>().ok()?)) });
        let (day, tries) = pairs.next().unwrap_or_default();
        Self { day, tries, chart: pairs.collect(), ..Default::default() }
    }

    pub fn tried(&mut self, who: EndpointId, id: u32) { self.tried_at(who, id, now(), Instant::now()); }

    fn tried_at(&mut self, who: EndpointId, id: u32, unix: u64, at: Instant) {
        if self.recent.len() > 10_000 { self.recent.retain(|_, t| at.saturating_duration_since(*t) < SAME_TRY); }
        if self.recent.insert((who, id), at).is_some_and(|t| at.saturating_duration_since(t) < SAME_TRY) { return; }
        let today = day(unix);
        if self.day != today { (self.day, self.tries) = (today, 0); }
        self.tries += 1;
    }

    /// Siapa mencari siapa tidak diingat lebih lama dari yang diperlukan.
    fn forget(&mut self) { self.recent.retain(|_, t| t.elapsed() < SAME_TRY); }

    fn today(&self, unix: u64) -> u32 { if self.day == day(unix) { self.tries } else { 0 } }

    fn plot(&mut self, unix: u64, online: u32) {
        self.chart.push_back((unix, online));
        while self.chart.front().is_some_and(|(t, _)| t + DAY < unix) { self.chart.pop_front(); }
    }

    fn text(&self) -> String {
        let mut s = format!("{} {}\n", self.day, self.tries);
        for (t, n) in &self.chart { let _ = writeln!(s, "{t} {n}"); }
        s
    }
}

impl Book {
    /// Menyimpan hitungan. Kegagalannya hanya dicatat: relay lebih penting.
    pub fn keep(&self) {
        let text = self.state.lock().unwrap().tally.text();
        let part = self.tally.with_extension("baru");
        if let Err(e) = std::fs::write(&part, text).and_then(|_| std::fs::rename(&part, &self.tally)) { tracing::warn!("menyimpan {}: {e}", self.tally.display()); }
    }

    fn numbers(&self) -> String {
        let (s, now) = (self.state.lock().unwrap(), now());
        let mut apps = BTreeMap::<_, u32>::new();
        for o in s.online.values() { *apps.entry((o.version.as_str(), o.system.name())).or_default() += 1; }
        let mut sessions: Vec<_> = s.online.iter().filter_map(|(pc, o)| {
            let ((began, l), id) = (o.session?, s.by_pc.get(pc)?);
            Some((began, json!({ "id": masked(*id), "on": o.system.name(), "from": l.from.name(), "route": l.route.to_string(), "secs": began.elapsed().as_secs() })))
        }).collect();
        sessions.sort_by_key(|(began, _)| *began);
        json!({
            "now": now, "online": s.online.len(), "known": s.by_id.len(), "tries": s.tally.today(now),
            "apps": apps.into_iter().map(|((v, on), n)| json!([v, on, n])).collect::<Vec<_>>(),
            "sessions": sessions.into_iter().map(|(_, j)| j).collect::<Vec<_>>(),
            "chart": s.tally.chart.iter().filter(|(t, _)| t + DAY >= now).collect::<Vec<_>>(),
        }).to_string()
    }
}

fn masked(id: u32) -> String { format!("{:03} ••• {:03}", id / 1_000_000, id % 1000) }

pub async fn keep_time(book: Arc<Book>) {
    loop {
        sleep(STEP).await;
        { let s = &mut *book.state.lock().unwrap(); s.tally.plot(now(), s.online.len() as u32); s.tally.forget(); s.forget(); }
        book.keep();
    }
}

pub async fn serve(l: TcpListener, book: Arc<Book>) {
    loop {
        // Gagal misalnya karena terlalu banyak berkas terbuka: jangan berputar tanpa jeda.
        let Ok((s, _)) = l.accept().await else { sleep(Duration::from_secs(1)).await; continue };
        let book = book.clone();
        tokio::spawn(async move { let _ = timeout(Duration::from_secs(10), answer(s, &book)).await; });
    }
}

/// HTTP seperlunya: satu GET per koneksi, cukup untuk nginx di depannya.
async fn answer(mut s: TcpStream, book: &Book) -> std::io::Result<()> {
    let mut ask = Vec::new();
    while !ask.windows(4).any(|w| w == b"\r\n\r\n") {
        if ask.len() > 32 * 1024 || s.read_buf(&mut ask).await? == 0 { return Err(Error::from(ErrorKind::InvalidData)); }
    }
    let line = String::from_utf8_lossy(ask.split(|b| *b == b'\r').next().unwrap_or_default()).into_owned();
    let mut words = line.split(' ');
    let (status, kind, body) = match (words.next(), words.next()) {
        (Some("GET"), Some("/admin")) => ("200 OK", "text/html", include_str!("admin.html").to_string()),
        (Some("GET"), Some("/admin/data")) => ("200 OK", "application/json", book.numbers()),
        _ => ("404 Not Found", "text/plain", "tidak ada".into()),
    };
    s.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Robots-Tag: noindex\r\nX-Frame-Options: DENY\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await?;
    s.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_survive_a_restart_and_start_over_at_midnight_in_jakarta() {
        let (a, b) = (iroh::SecretKey::generate().public(), iroh::SecretKey::generate().public());
        // 23.59 WIB, yaitu 16.59 UTC.
        let (late, t) = (20_000 * DAY + 16 * 3600 + 59 * 60, Instant::now());
        let mut n = Tally::default();
        n.tried_at(a, 1, late, t);
        n.tried_at(a, 1, late + 5, t + Duration::from_secs(5));
        n.tried_at(b, 1, late + 5, t + Duration::from_secs(5));
        n.tried_at(a, 2, late + 6, t + Duration::from_secs(6));
        assert_eq!(n.today(late), 3, "yang diulang dihitung lagi, atau orang lain tidak dihitung");
        n.plot(late - DAY - 1, 9);
        n.plot(late, 4);
        let file = std::env::temp_dir().join(format!("rf-angka-{}", a.fmt_short()));
        std::fs::write(&file, n.text() + "123").unwrap();
        let mut n = Tally::open(&file);
        std::fs::remove_file(file).unwrap();
        assert_eq!((n.today(late), n.chart.iter().copied().collect::<Vec<_>>()), (3, vec![(late, 4)]));
        assert_eq!(n.today(late + 60), 0);
        n.tried_at(a, 1, late + 60, t);
        assert_eq!(n.today(late + 60), 1);
    }

    #[test]
    fn ids_are_masked() { assert_eq!(masked(482_045_007), "482 ••• 007"); }
}
