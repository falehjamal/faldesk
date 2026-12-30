//! Frame video dipecah jadi datagram, disusun ulang di viewer, dan potongan
//! yang hilang diminta ulang (NACK). Keyframe baru diminta hanya bila gagal.
use bytes::{BufMut, Bytes, BytesMut};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

pub const HEADER_LEN: usize = 18;
const KIND_VIDEO: u8 = 1;
const FLAG_KEY: u8 = 1;
const MAX_FRAGS: usize = 8192;
/// Tertinggal lebih jauh dari ini, mengejar lebih mahal daripada keyframe baru.
const HORIZON: u32 = 120;
const KEY_RETRY: Duration = Duration::from_millis(250);
/// Frame lama yang disimpan untuk dikirim ulang, di luar yang terbaru.
const MAX_HISTORY: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header { pub frame: u32, pub idx: u16, pub count: u16, pub key: bool, pub ts_us: u64 }

impl Header {
    fn write(&self, out: &mut BytesMut) {
        out.put_u8(KIND_VIDEO);
        out.put_u8(if self.key { FLAG_KEY } else { 0 });
        out.put_u32_le(self.frame);
        out.put_u16_le(self.idx);
        out.put_u16_le(self.count);
        out.put_u64_le(self.ts_us);
    }

    pub fn parse(d: &[u8]) -> Option<Self> {
        if d.len() < HEADER_LEN || d[0] != KIND_VIDEO { return None; }
        let h = Self {
            key: d[1] & FLAG_KEY != 0,
            frame: u32::from_le_bytes(d[2..6].try_into().ok()?),
            idx: u16::from_le_bytes(d[6..8].try_into().ok()?),
            count: u16::from_le_bytes(d[8..10].try_into().ok()?),
            ts_us: u64::from_le_bytes(d[10..18].try_into().ok()?),
        };
        (h.idx < h.count && h.count as usize <= MAX_FRAGS).then_some(h)
    }
}

/// Sisi host. Menyimpan beberapa frame terakhir untuk dikirim ulang.
pub struct Packetizer { next: u32, keep: usize, history: VecDeque<(u32, Vec<Bytes>)>, held: usize }

impl Packetizer {
    pub fn new(keep: usize) -> Self { Self { next: 0, keep: keep.max(1), history: VecDeque::new(), held: 0 } }

    pub fn head(&self) -> Option<u32> { self.next.checked_sub(1) }

    /// `None` bila frame kosong atau tidak muat dalam batas jumlah potongan.
    pub fn packetize(&mut self, data: &[u8], key: bool, ts_us: u64, max_datagram: usize) -> Option<&[Bytes]> {
        let room = max_datagram.checked_sub(HEADER_LEN).filter(|r| *r > 0)?;
        let count = data.len().div_ceil(room);
        if count == 0 || count > MAX_FRAGS { return None; }
        let frame = self.next;
        // Satu alokasi untuk seluruh frame; paketnya hanya potongan darinya.
        let mut all = BytesMut::with_capacity(data.len() + count * HEADER_LEN);
        let packets: Vec<Bytes> = data.chunks(room).enumerate().map(|(i, chunk)| {
            Header { frame, idx: i as u16, count: count as u16, key, ts_us }.write(&mut all);
            all.extend_from_slice(chunk);
            all.split().freeze()
        }).collect();
        self.next += 1;
        self.held += size(&packets);
        self.history.push_back((frame, packets));
        while self.history.len() > self.keep || (self.held > MAX_HISTORY && self.history.len() > 1) {
            if let Some((_, old)) = self.history.pop_front() { self.held -= size(&old); }
        }
        self.history.back().map(|(_, p)| p.as_slice())
    }

    pub fn resend(&self, frame: u32, missing: &[u16]) -> Vec<Bytes> {
        let Some((_, p)) = self.history.iter().find(|(f, _)| *f == frame) else { return vec![] };
        if missing.is_empty() { return p.clone(); }
        missing.iter().filter_map(|i| p.get(*i as usize).cloned()).collect()
    }
}

fn size(packets: &[Bytes]) -> usize { packets.iter().map(Bytes::len).sum() }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame { pub id: u32, pub key: bool, pub ts_us: u64, pub data: Vec<u8> }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feedback { Nack { frame: u32, missing: Vec<u16> }, RequestKeyframe }

/// `count == 0` berarti frame diketahui ada, tapi belum satu paket pun tiba.
struct Partial {
    count: u16, received: u16, high: u16, key: bool, ts_us: u64,
    first_seen: Instant, last_rx: Instant, last_nack: Option<Instant>,
    got: Vec<Option<Bytes>>,
}

impl Partial {
    fn unknown(now: Instant) -> Self {
        Self { count: 0, received: 0, high: 0, key: false, ts_us: 0, first_seen: now, last_rx: now, last_nack: None, got: vec![] }
    }

    fn complete(&self) -> bool { self.count > 0 && self.received == self.count }

    /// Sudah diminta ulang, tapi tidak ada kemajuan lagi.
    fn stalled(&self, now: Instant, deadline: Duration) -> bool {
        !self.complete() && self.last_nack.is_some() && now - self.last_rx > deadline
    }

    /// Potongan yang patut diminta ulang sekarang, atau `None` bila belum waktunya.
    /// `all_sent`: terbukti host sudah mengirim seluruh frame ini. Tanpa bukti,
    /// ekornya mungkin masih di jalan, yang di jaringan lambat bisa lama.
    fn nack(&mut self, all_sent: bool, now: Instant, rtt: Duration) -> Option<Vec<u16>> {
        let retry = rtt.mul_f32(1.5).max(Duration::from_millis(15));
        // Jeda kecil memberi kesempatan paket yang hanya tertukar urutannya.
        if self.complete() || now - self.first_seen < Duration::from_millis(5) { return None; }
        if self.last_nack.is_some_and(|t| now - t < retry) { return None; }
        if self.count == 0 {
            if !all_sent { return None; }
            self.last_nack = Some(now);
            return Some(vec![]);
        }
        let end = if all_sent { self.count } else { self.high };
        let missing: Vec<u16> = (0..end).filter(|i| self.got[*i as usize].is_none()).collect();
        if missing.is_empty() { return None; }
        self.last_nack = Some(now);
        Some(missing)
    }
}

/// Sisi viewer. Mengeluarkan frame berurutan yang aman untuk decoder.
pub struct Reassembler {
    next: u32,
    /// Frame tertinggi yang paketnya pernah tiba.
    seen: Option<u32>,
    /// Frame tertinggi yang menurut host sudah habis terkirim.
    head: Option<(u32, Instant)>,
    waiting_key: bool,
    last_key_req: Instant,
    frames: BTreeMap<u32, Partial>,
    received: u32,
    lost: u32,
}

impl Reassembler {
    pub fn new(now: Instant) -> Self {
        Self { next: 0, seen: None, head: None, waiting_key: true, last_key_req: now, frames: BTreeMap::new(), received: 0, lost: 0 }
    }

    /// Tidak ada frame yang sedang ditunggu, jadi `poll` belum perlu dipanggil.
    pub fn is_idle(&self) -> bool {
        !self.waiting_key && self.frames.is_empty() && self.seen.max(self.head.map(|(f, _)| f)).is_none_or(|h| h < self.next)
    }

    /// Diterima dan hilang sejak panggilan terakhir, untuk pengatur bitrate host.
    pub fn take_stats(&mut self) -> (u32, u32) {
        (std::mem::take(&mut self.received), std::mem::take(&mut self.lost))
    }

    /// Host memberi tahu bahwa semua paket sampai `frame` sudah dikirim.
    pub fn note_head(&mut self, frame: u32, now: Instant) {
        if self.head.is_none_or(|(f, _)| frame > f) { self.head = Some((frame, now)); }
    }

    pub fn insert(&mut self, d: Bytes, now: Instant) -> bool {
        let Some(h) = Header::parse(&d) else { return false };
        if h.frame < self.next { return false; }
        self.seen = self.seen.max(Some(h.frame));
        let p = self.frames.entry(h.frame).or_insert_with(|| Partial::unknown(now));
        if p.count == 0 {
            (p.count, p.key, p.ts_us) = (h.count, h.key, h.ts_us);
            p.got = vec![None; h.count as usize];
        }
        if p.count != h.count || p.got[h.idx as usize].is_some() { return false; }
        p.got[h.idx as usize] = Some(d.slice(HEADER_LEN..));
        p.received += 1;
        p.high = p.high.max(h.idx);
        p.last_rx = now;
        self.received += 1;
        while self.frames.len() > HORIZON as usize * 2 { self.frames.pop_first(); }
        true
    }

    /// Frame berikutnya yang bisa didekode, melompat ke keyframe bila perlu.
    pub fn pop(&mut self) -> Option<Frame> {
        let id = if !self.waiting_key && self.frames.get(&self.next).is_some_and(Partial::complete) {
            self.next
        } else {
            *self.frames.iter().find(|(_, p)| p.key && p.complete())?.0
        };
        self.frames = self.frames.split_off(&id);
        let p = self.frames.remove(&id)?;
        self.next = id + 1;
        self.waiting_key = false;
        let mut data = Vec::with_capacity(p.got.iter().flatten().map(Bytes::len).sum());
        for b in p.got.iter().flatten() { data.extend_from_slice(b); }
        Some(Frame { id, key: p.key, ts_us: p.ts_us, data })
    }

    /// Panggil tiap beberapa milidetik; hasilnya dikirim ke host.
    pub fn poll(&mut self, now: Instant, rtt: Duration) -> Vec<Feedback> {
        let mut out = vec![];
        // Longgar: kiriman ulang pun ikut antre di router yang penuh, dan menyerah
        // terlalu cepat menukar satu paket hilang dengan satu keyframe besar.
        let deadline = (rtt * 6).max(Duration::from_millis(400));
        // Jeda kecil memberi kesempatan datagram yang tersalip pesan `Head`.
        let head = self.head.filter(|(_, at)| now - *at >= Duration::from_millis(5)).map(|(f, _)| f);
        let highest = self.seen.max(head);

        if let Some(highest) = highest.filter(|h| !self.waiting_key && *h >= self.next) {
            if highest - self.next > HORIZON {
                self.waiting_key = true;
            } else {
                for id in self.next..=highest { self.frames.entry(id).or_insert_with(|| Partial::unknown(now)); }
                self.waiting_key = self.frames[&self.next].stalled(now, deadline);
            }
            if self.waiting_key {
                self.last_key_req = now;
                return vec![Feedback::RequestKeyframe];
            }
        }
        let waiting = self.waiting_key;
        let mut key_coming = false;
        for (id, p) in self.frames.iter_mut().filter(|(_, p)| !waiting || p.key) {
            key_coming |= p.key && !p.stalled(now, deadline);
            let first = p.last_nack.is_none();
            let all_sent = self.seen.is_some_and(|s| *id < s) || head.is_some_and(|h| *id <= h);
            if let Some(missing) = p.nack(all_sent, now, rtt) {
                if first { self.lost += missing.len().max(1) as u32; }
                out.push(Feedback::Nack { frame: *id, missing });
            }
        }
        // Keyframe yang sedang mengalir tidak boleh diganti: di jaringan lambat
        // permintaan berulang membuat tidak satu pun pernah selesai.
        if waiting && !key_coming && now - self.last_key_req >= KEY_RETRY.max(rtt * 3) {
            self.last_key_req = now;
            out.push(Feedback::RequestKeyframe);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    fn body(i: u32) -> Vec<u8> { (0..3000 + i as usize * 7 % 2000).map(|b| (b as u32 ^ i) as u8).collect() }

    #[test]
    fn splits_and_rebuilds() {
        let t = Instant::now();
        let (mut tx, mut rx) = (Packetizer::new(8), Reassembler::new(t));
        let packets = tx.packetize(&body(0), true, 42, 1200).unwrap().to_vec();
        assert!(packets.len() > 1 && packets.iter().all(|p| p.len() <= 1200));
        for p in packets.into_iter().rev() { assert!(rx.insert(p, t)); }
        assert_eq!(rx.pop().unwrap(), Frame { id: 0, key: true, ts_us: 42, data: body(0) });
        assert!(rx.pop().is_none());
    }

    #[test]
    fn rejects_garbage() {
        let t = Instant::now();
        let mut rx = Reassembler::new(t);
        assert!(!rx.insert(Bytes::from_static(b"x"), t));
        assert!(!rx.insert(Bytes::from(vec![1u8; HEADER_LEN]), t) || rx.pop().is_none());
        assert!(Packetizer::new(1).packetize(&[1], true, 0, HEADER_LEN).is_none());
    }

    #[test]
    fn history_is_bounded_by_size_but_always_keeps_the_newest() {
        let mut tx = Packetizer::new(120);
        for i in 0..30 { tx.packetize(&vec![i; 1_000_000], false, 0, 1200).unwrap(); }
        assert!(tx.held <= MAX_HISTORY && tx.held == tx.history.iter().map(|(_, p)| size(p)).sum::<usize>());
        assert!(tx.resend(0, &[]).is_empty() && !tx.resend(29, &[]).is_empty());
        tx.packetize(&vec![1; MAX_HISTORY], true, 0, 1200).unwrap();
        assert!(tx.history.len() == 1 && !tx.resend(30, &[]).is_empty());
    }

    /// Viewer yang menganggur tidak bekerja, tapi harus bangun untuk setiap kabar.
    #[test]
    fn idle_only_when_nothing_is_missing() {
        let (t, mut tx) = (Instant::now(), Packetizer::new(8));
        let mut rx = Reassembler::new(t);
        assert!(!rx.is_idle(), "masih menunggu keyframe pertama");
        let p = tx.packetize(&body(0), true, 0, 1200).unwrap().to_vec();
        rx.insert(p[0].clone(), t);
        assert!(!rx.is_idle());
        for p in &p[1..] { rx.insert(p.clone(), t); }
        rx.pop().unwrap();
        assert!(rx.is_idle());
        rx.note_head(0, t);
        assert!(rx.is_idle(), "sudah ditampilkan");
        rx.note_head(1, t);
        assert!(!rx.is_idle(), "frame 1 hilang seluruhnya");
    }

    struct Net { loss: u64, delay: u64, kbps: u64, blackout: std::ops::Range<u64>, key_size: usize, delta_size: usize, fps_ms: u64 }
    const GOOD: Net = Net { loss: 0, delay: 5, kbps: 20_000, blackout: 0..0, key_size: 5000, delta_size: 3000, fps_ms: 16 };

    fn content(n: &Net, id: u32, key: bool) -> Vec<u8> {
        let len = if key { n.key_size } else { n.delta_size + id as usize * 7 % 500 };
        (0..len).map(|b| (b as u32 ^ id) as u8).collect()
    }

    /// Host dan viewer lengkap di atas link palsu dengan kapasitas dan antrean.
    fn simulate(n: Net) -> (Vec<(u64, Frame)>, u32, u32) {
        use crate::pacer::Pacer;
        let (t0, mut seed) = (Instant::now(), 0x9E37_79B9_7F4A_7C15u64);
        let (mut tx, mut rx, mut pacer) = (Packetizer::new(120), Reassembler::new(t0), Pacer::new(t0));
        let (mut wire, mut back) = (VecDeque::<(f64, Bytes)>::new(), VecDeque::<(u64, Feedback)>::new());
        let mut heads = VecDeque::<(f64, u32)>::new();
        let (mut got, mut key_reqs, mut want_key, mut free, mut told) = (vec![], 0, true, 0f64, None);
        for ms in 0..4000u64 {
            let now = t0 + MS(ms);
            while back.front().is_some_and(|(t, _)| *t <= ms) {
                match back.pop_front().unwrap().1 {
                    Feedback::Nack { frame, missing } => pacer.push_resend(tx.resend(frame, &missing)),
                    Feedback::RequestKeyframe => { key_reqs += 1; want_key |= !pacer.key_queued(); }
                }
            }
            // Kontrak host: jangan menumpuk frame, dan layani keyframe walau layar diam.
            let bps = n.kbps as u32 * 700;
            if ms % n.fps_ms == 0 && (want_key || (ms < 3000 && pacer.drain_time(bps) < MS(50))) {
                let (id, key) = (tx.next, std::mem::take(&mut want_key));
                let packets = tx.packetize(&content(&n, id, key), key, ms, 1200).unwrap().to_vec();
                pacer.push_frame(&packets, key);
            }
            for p in pacer.take(now, bps) {
                seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17;
                free = free.max(ms as f64) + p.len() as f64 * 8.0 / n.kbps as f64;
                let lost = seed % 100 < n.loss || n.blackout.contains(&ms) || free - ms as f64 > 250.0;
                if !lost { wire.push_back((free + n.delay as f64, p)); }
            }
            if pacer.is_empty() && told != tx.head() {
                told = tx.head();
                // Stream andal: tetap sampai, paling lambat setelah blackout usai.
                let at = if n.blackout.contains(&ms) { n.blackout.end as f64 } else { free.max(ms as f64) };
                heads.push_back((at + n.delay as f64, told.unwrap()));
            }
            while wire.front().is_some_and(|(t, _)| *t <= ms as f64) { rx.insert(wire.pop_front().unwrap().1, now); }
            while heads.front().is_some_and(|(t, _)| *t <= ms as f64) { rx.note_head(heads.pop_front().unwrap().1, now); }
            got.extend(std::iter::from_fn(|| rx.pop()).map(|f| (ms, f)));
            if ms % 5 == 0 { back.extend(rx.poll(now, MS(n.delay * 2)).into_iter().map(|f| (ms + n.delay, f))); }
        }
        let sane = got.windows(2).all(|w| w[1].1.id == w[0].1.id + 1 || (w[1].1.key && w[1].1.id > w[0].1.id));
        assert!(sane, "decoder menerima frame tanpa referensinya");
        assert!(got.iter().all(|(_, f)| f.data == content(&n, f.id, f.key)), "isi frame rusak");
        assert_eq!(got.last().unwrap().1.id, tx.head().unwrap(), "frame terakhir tidak sampai");
        (got, tx.next, key_reqs)
    }

    #[test]
    fn five_percent_loss_drops_no_frame() {
        let (got, sent, key_reqs) = simulate(Net { loss: 5, ..GOOD });
        assert_eq!((got.len() as u32, key_reqs), (sent, 0));
    }

    #[test]
    fn heavy_loss_still_reaches_the_last_frame() { simulate(Net { loss: 25, delay: 20, ..GOOD }); }

    /// Mencakup hilangnya frame-frame terakhir sebelum layar diam.
    #[test]
    fn recovers_after_blackout_even_when_screen_goes_idle() {
        for blackout in [1000..1600, 2900..3050] { simulate(Net { blackout, ..GOOD }); }
    }

    /// Keyframe 100 KB di 1 Mbps butuh ~1 detik. Ia harus selesai, bukan
    /// dianggap hilang lalu diminta ulang tanpa akhir.
    #[test]
    fn big_keyframe_on_slow_link_arrives_once() {
        for loss in [0, 3] {
            let slow = Net { loss, delay: 40, kbps: 1000, key_size: 100_000, delta_size: 4000, fps_ms: 66, ..GOOD };
            let (got, sent, key_reqs) = simulate(slow);
            assert_eq!(key_reqs, 0, "loss {loss}%");
            assert!(got[0].0 < 1600, "gambar pertama baru muncul di {} ms", got[0].0);
            assert_eq!(got.len() as u32, sent);
        }
    }
}
