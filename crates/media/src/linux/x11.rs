//! Yang dipakai bersama oleh semua yang berbicara dengan server X.
use crate::gpu::Pixels;
use anyhow::{Context, Result, bail, ensure};
use std::os::fd::AsRawFd;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::shm::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ImageOrder, Screen};
use x11rb::rust_connection::RustConnection;

pub fn connect() -> Result<(RustConnection, Screen)> {
    let (c, n) = x11rb::connect(None).context("layar X11 tidak ditemukan")?;
    let s = c.setup().roots[n].clone();
    Ok((c, s))
}

/// Yang lain hampir tidak pernah ada, dan butuh pengubahan warna tersendiri.
pub fn check_format(c: &RustConnection, s: &Screen) -> Result<()> {
    let f = c.setup();
    let bits = f.pixmap_formats.iter().find(|p| p.depth == s.root_depth).map(|p| p.bits_per_pixel);
    let red = s.allowed_depths.iter().flat_map(|d| &d.visuals).find(|v| v.visual_id == s.root_visual).map(|v| v.red_mask);
    ensure!(bits == Some(32) && red == Some(0xff0000) && f.image_byte_order == ImageOrder::LSB_FIRST, "layar dengan warna {} bit belum didukung", s.root_depth);
    Ok(())
}

/// Tidur sampai server X mengirim sesuatu, atau waktunya habis.
pub fn wait(c: &RustConnection, limit: Duration) {
    let _ = c.flush();
    let mut p = libc::pollfd { fd: c.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // Dibulatkan ke atas, supaya sisa di bawah satu milidetik tidak menjadi putaran kosong.
    let ms = limit.as_micros().div_ceil(1000).min(60_000) as i32;
    // SAFETY: `p` hidup selama pemanggilan, dan jumlahnya satu.
    unsafe { libc::poll(&mut p, 1, ms) };
}

/// Memori yang dibagi dengan server X, jadi gambarnya tidak lewat soket.
pub struct Shared { pub seg: shm::Seg, at: *mut u8, len: usize }
// SAFETY: memorinya milik proses ini, dan `Shared` tidak bisa dibagi antar thread.
unsafe impl Send for Shared {}

impl Shared {
    pub fn new(c: &RustConnection, len: usize) -> Result<Self> {
        c.shm_query_version()?.reply().context("server X tanpa MIT-SHM")?;
        // SAFETY: segmennya baru dibuat dan ditandai dihapus setelah kedua pihak memegangnya.
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | 0o600);
            ensure!(id >= 0, "memori bersama: {}", std::io::Error::last_os_error());
            let at = libc::shmat(id, std::ptr::null(), 0);
            let seg = c.generate_id()?;
            let ok = at as isize != -1 && c.shm_attach(seg, id as u32, false)?.check().is_ok();
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            if !ok {
                if at as isize != -1 { libc::shmdt(at); }
                bail!("server X menolak memori bersama");
            }
            Ok(Self { seg, at: at.cast(), len })
        }
    }
}

// SAFETY untuk keduanya: `at` menunjuk `len` byte yang hidup selama `self`. Server X hanya
// menulis atau membacanya atas permintaan pemiliknya, yang selalu ditunggu sampai selesai.
impl Pixels for Shared {
    fn get(&self) -> &[u8] { unsafe { std::slice::from_raw_parts(self.at, self.len) } }
    fn get_mut(&mut self) -> &mut [u8] { unsafe { std::slice::from_raw_parts_mut(self.at, self.len) } }
}
// SAFETY: alamatnya dari `shmat`. Server melepas miliknya saat koneksinya ditutup.
impl Drop for Shared { fn drop(&mut self) { unsafe { libc::shmdt(self.at.cast()); } } }
