//! Gambar layar Wayland dari PipeWire. Pustakanya dimuat saat berjalan, jadi FalDesk
//! tetap bisa dibuka di Linux tanpa PipeWire, dan tidak perlu apa-apa saat dibangun.
//! Bentuk data di sini mengikuti ABI `libpipewire-0.3`, yang tidak berubah sejak 0.3.
use crate::gpu::Texture;
use anyhow::{Context, Result, bail, ensure};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::fd::RawFd;
use std::ptr::null_mut;
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

type Ptr = *mut c_void;

macro_rules! library {
    ($($name:ident: fn($($a:ty),*) $(-> $r:ty)?;)*) => {
        struct Lib { $($name: unsafe extern "C" fn($($a),*) $(-> $r)?,)* }
        impl Lib {
            fn load() -> Result<Self> {
                // SAFETY: nama dan bentuk fungsinya dari header PipeWire, dan pustakanya tidak pernah dilepas.
                unsafe {
                    let lib = libc::dlopen(c"libpipewire-0.3.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                    ensure!(!lib.is_null(), "PipeWire tidak terpasang");
                    $(
                        let f = libc::dlsym(lib, concat!(stringify!($name), "\0").as_ptr().cast());
                        ensure!(!f.is_null(), "PipeWire terlalu lama: tanpa {}", stringify!($name));
                        let $name = std::mem::transmute::<Ptr, unsafe extern "C" fn($($a),*) $(-> $r)?>(f);
                    )*
                    let all = Self { $($name),* };
                    (all.pw_init)(null_mut(), null_mut());
                    Ok(all)
                }
            }
        }
    };
}

library! {
    pw_init: fn(Ptr, Ptr);
    pw_properties_new_string: fn(*const c_char) -> Ptr;
    pw_thread_loop_new: fn(*const c_char, Ptr) -> Ptr;
    pw_thread_loop_destroy: fn(Ptr);
    pw_thread_loop_start: fn(Ptr) -> c_int;
    pw_thread_loop_stop: fn(Ptr);
    pw_thread_loop_lock: fn(Ptr);
    pw_thread_loop_unlock: fn(Ptr);
    pw_thread_loop_get_loop: fn(Ptr) -> Ptr;
    pw_context_new: fn(Ptr, Ptr, usize) -> Ptr;
    pw_context_destroy: fn(Ptr);
    pw_context_connect_fd: fn(Ptr, c_int, Ptr, usize) -> Ptr;
    pw_core_disconnect: fn(Ptr) -> c_int;
    pw_stream_new: fn(Ptr, *const c_char, Ptr) -> Ptr;
    pw_stream_destroy: fn(Ptr);
    pw_stream_add_listener: fn(Ptr, *mut Hook, *const Events, Ptr);
    pw_stream_connect: fn(Ptr, c_int, u32, c_int, *const *const u64, u32) -> c_int;
    pw_stream_update_params: fn(Ptr, *const *const u64, u32) -> c_int;
    pw_stream_dequeue_buffer: fn(Ptr) -> *mut Buffer;
    pw_stream_queue_buffer: fn(Ptr, *mut Buffer) -> c_int;
}

static LIB: LazyLock<Option<Lib>> = LazyLock::new(|| Lib::load().inspect_err(|e| tracing::warn!("{e:#}")).ok());

pub fn available() -> bool { LIB.is_some() }

/// `spa_hook`, yang isinya milik PipeWire.
#[repr(C)]
struct Hook([Ptr; 6]);

#[repr(C)]
struct Events {
    version: u32,
    destroy: Option<unsafe extern "C" fn(Ptr)>,
    state_changed: Option<unsafe extern "C" fn(Ptr, c_int, c_int, *const c_char)>,
    control_info: Option<unsafe extern "C" fn()>,
    io_changed: Option<unsafe extern "C" fn()>,
    param_changed: Option<unsafe extern "C" fn(Ptr, u32, *const u32)>,
    add_buffer: Option<unsafe extern "C" fn()>,
    remove_buffer: Option<unsafe extern "C" fn(Ptr, *mut Buffer)>,
    process: Option<unsafe extern "C" fn(Ptr)>,
    drained: Option<unsafe extern "C" fn()>,
    command: Option<unsafe extern "C" fn()>,
    trigger_done: Option<unsafe extern "C" fn()>,
}

/// Hanya awalnya; sisanya bertambah di versi baru.
#[repr(C)]
struct Buffer { buffer: *const Spa }
#[repr(C)]
struct Spa { n_metas: u32, n_datas: u32, metas: Ptr, datas: *const Data }
#[repr(C)]
struct Data { kind: u32, flags: u32, fd: i64, mapoffset: u32, maxsize: u32, data: *const u8, chunk: *const Chunk }
#[repr(C)]
struct Chunk { offset: u32, size: u32, stride: i32, flags: i32 }

const MEM_PTR: u32 = 1;
const MEM_FD: u32 = 2;
/// Isinya rusak atau kosong.
const BAD: i32 = 1 | 2;

// ---------------------------------------------------------------- bentuk SPA

const ID: u32 = 3;
const INT: u32 = 4;
const RECTANGLE: u32 = 10;
const FRACTION: u32 = 11;
const OBJECT: u32 = 15;
const CHOICE: u32 = 19;
const RANGE: u32 = 1;
const ENUM: u32 = 3;
const FLAGS: u32 = 4;

const FORMAT: (u32, u32) = (0x40003, 3);
const BUFFERS: (u32, u32) = (0x40004, 5);
const GOT_FORMAT: u32 = 4;
const PIXEL: u32 = 0x20001;
const SIZE: u32 = 0x20003;
const RATE: u32 = 0x20004;
const MAX_RATE: u32 = 0x20005;

const BGRX: u32 = 8;
const BGRA: u32 = 12;
const RGBX: u32 = 7;
const RGBA: u32 = 11;

/// Satu objek SPA, dari isian berupa kunci, jenis nilai, lalu pilihannya: bentuk dan semua nilainya.
fn object((kind, id): (u32, u32), props: &[(u32, u32, Option<u32>, &[u32])]) -> Vec<u64> {
    let mut w = vec![0, OBJECT, kind, id];
    for (key, of, choice, values) in props {
        let each = match *of { RECTANGLE | FRACTION => 2, _ => 1 };
        w.extend([*key, 0]);
        match choice {
            Some(c) => w.extend([16 + values.len() as u32 * 4, CHOICE, *c, 0, each * 4, *of]),
            None => w.extend([each * 4, *of]),
        }
        w.extend(*values);
        if w.len() % 2 == 1 { w.push(0); }
    }
    w[0] = (w.len() as u32 - 2) * 4;
    w.as_chunks::<2>().0.iter().map(|[a, b]| *a as u64 | (*b as u64) << 32).collect()
}

/// Warna dan ukuran yang akhirnya disepakati.
fn agreed(w: &[u32]) -> Option<(u32, (u32, u32))> {
    let (mut pixel, mut size, mut at) = (None, None, 4);
    while let Some([key, _, len, kind]) = w.get(at..at + 4) {
        let v = at + 4 + if *kind == CHOICE { 4 } else { 0 };
        match *key { PIXEL => pixel = w.get(v).copied(), SIZE => size = Some((*w.get(v)?, *w.get(v + 1)?)), _ => {} }
        at += 4 + (*len as usize).div_ceil(8) * 2;
    }
    Some((pixel?, size?))
}

// ---------------------------------------------------------------- aliran

#[derive(Default)]
struct Now { format: Option<(u32, (u32, u32))>, /** Gambar terbaru yang belum diambil. */ held: Option<*mut Buffer>, over: Option<String> }

struct Shared { lib: &'static Lib, stream: Ptr, now: Mutex<Now>, news: Condvar }

/// Semua panggilan balik datang dari thread milik PipeWire, selagi kuncinya dipegang.
unsafe fn shared<'a>(data: Ptr) -> &'a Shared { unsafe { &*data.cast::<Shared>() } }

unsafe extern "C" fn on_state(data: Ptr, old: c_int, new: c_int, error: *const c_char) {
    // SAFETY: `error` kosong atau teks yang hidup selama panggilan ini.
    let (s, why) = unsafe { (shared(data), if error.is_null() { None } else { Some(CStr::from_ptr(error).to_string_lossy().into_owned()) }) };
    // Kembali ke 0 (terputus) setelah sempat tersambung, atau -1 (galat).
    if new < 0 || new == 0 && old > 0 {
        s.now.lock().unwrap().over = Some(why.unwrap_or_else(|| "layar berhenti dibagikan".into()));
        s.news.notify_all();
    }
}

unsafe extern "C" fn on_param(data: Ptr, id: u32, pod: *const u32) {
    if id != GOT_FORMAT || pod.is_null() { return; }
    // SAFETY: kata pertamanya jumlah byte sesudah dua kata pembuka.
    let (s, w) = unsafe { (shared(data), std::slice::from_raw_parts(pod, 2 + *pod as usize / 4)) };
    s.now.lock().unwrap().format = agreed(w);
    // Memori biasa, karena encoder-nya di CPU; yang di GPU tidak bisa dibaca tanpa bantuan drivernya.
    let p = object(BUFFERS, &[(1, INT, Some(RANGE), &[3, 2, 8]), (6, INT, Some(FLAGS), &[1 << MEM_PTR | 1 << MEM_FD])]);
    // SAFETY: `p` disalin sebelum panggilan ini selesai.
    unsafe { (s.lib.pw_stream_update_params)(s.stream, &p.as_ptr(), 1) };
}

unsafe extern "C" fn on_remove(data: Ptr, b: *mut Buffer) {
    // SAFETY: lihat `shared`.
    let s = unsafe { shared(data) };
    let mut n = s.now.lock().unwrap();
    if n.held == Some(b) { n.held = None; }
}

unsafe extern "C" fn on_process(data: Ptr) {
    // SAFETY: penampung yang diambil dari aliran tetap sah sampai dikembalikan atau `on_remove`.
    unsafe {
        let s = shared(data);
        let mut n = s.now.lock().unwrap();
        loop {
            let b = (s.lib.pw_stream_dequeue_buffer)(s.stream);
            if b.is_null() { break; }
            // Yang kosong hanya kabar, misalnya kursornya bergerak.
            let back = if picture(b).is_some() { n.held.replace(b) } else { Some(b) };
            if let Some(b) = back { (s.lib.pw_stream_queue_buffer)(s.stream, b); }
        }
        if n.held.is_some() { s.news.notify_all(); }
    }
}

/// Isi satu penampung dan jarak antar barisnya.
unsafe fn picture<'a>(b: *mut Buffer) -> Option<(&'a [u8], usize)> {
    // SAFETY: penampungnya milik aliran yang kuncinya dipegang, dan batasnya dari PipeWire sendiri.
    unsafe {
        let all = (*b).buffer.as_ref()?;
        let d = all.datas.as_ref().filter(|_| all.n_datas > 0)?;
        let c = d.chunk.as_ref()?;
        if d.data.is_null() || c.size == 0 || c.flags & BAD != 0 || c.stride <= 0 || c.offset >= d.maxsize { return None; }
        Some((std::slice::from_raw_parts(d.data.add(c.offset as usize), (d.maxsize - c.offset) as usize), c.stride as usize))
    }
}

pub enum Frame { None, New, Resized }

/// Layar yang sedang dialirkan. Hanya desktopnya yang menentukan kapan ada gambar baru,
/// jadi layar yang diam tidak memakai CPU.
pub struct Stream { lib: &'static Lib, looper: Ptr, context: Ptr, core: Ptr, _hook: Box<Hook>, s: Box<Shared> }
// SAFETY: PipeWire boleh dipakai dari thread mana pun selama kuncinya dipegang, dan `Shared` dijaga `Mutex`.
unsafe impl Send for Stream {}

static EVENTS: Events = Events {
    version: 2, destroy: None, state_changed: Some(on_state), control_info: None, io_changed: None, param_changed: Some(on_param),
    add_buffer: None, remove_buffer: Some(on_remove), process: Some(on_process), drained: None, command: None, trigger_done: None,
};

impl Stream {
    /// `fd` menjadi milik PipeWire.
    pub fn open(fd: RawFd, node: u32) -> Result<Self> {
        let Some(lib) = &*LIB else { bail!("PipeWire tidak terpasang") };
        let s = Box::new(Shared { lib, stream: null_mut(), now: Mutex::default(), news: Condvar::new() });
        let mut me = Self { lib, looper: null_mut(), context: null_mut(), core: null_mut(), _hook: Box::new(Hook([null_mut(); 6])), s };
        // SAFETY: urutannya sesuai contoh PipeWire. `Hook` dan `Shared` tidak pindah tempat, dan
        // `drop` menghentikan alirannya sebelum keduanya dilepas, juga bila berhenti di tengah.
        unsafe {
            me.looper = (lib.pw_thread_loop_new)(c"faldesk".as_ptr(), null_mut());
            ensure!(!me.looper.is_null(), "PipeWire tidak bisa dimulai");
            me.context = (lib.pw_context_new)((lib.pw_thread_loop_get_loop)(me.looper), null_mut(), 0);
            ensure!(!me.context.is_null(), "PipeWire tidak bisa dimulai");
            ensure!((lib.pw_thread_loop_start)(me.looper) >= 0, "PipeWire tidak bisa dimulai");
            (lib.pw_thread_loop_lock)(me.looper);
            let r = me.connect(fd, node);
            (lib.pw_thread_loop_unlock)(me.looper);
            r?;
        }
        Ok(me)
    }

    unsafe fn connect(&mut self, fd: RawFd, node: u32) -> Result<()> {
        let lib = self.lib;
        // SAFETY: dipanggil `open` selagi kuncinya dipegang.
        unsafe {
            self.core = (lib.pw_context_connect_fd)(self.context, fd, null_mut(), 0);
            ensure!(!self.core.is_null(), "PipeWire menolak: {}", std::io::Error::last_os_error());
            let about = CString::new("media.type=Video media.category=Capture media.role=Screen")?;
            self.s.stream = (lib.pw_stream_new)(self.core, c"FalDesk".as_ptr(), (lib.pw_properties_new_string)(about.as_ptr()));
            ensure!(!self.s.stream.is_null(), "PipeWire tidak memberi aliran");
            (lib.pw_stream_add_listener)(self.s.stream, &mut *self._hook, &EVENTS, (&raw const *self.s).cast_mut().cast());
            let want = object(FORMAT, &[
                (1, ID, None, &[2]), (2, ID, None, &[1]),
                (PIXEL, ID, Some(ENUM), &[BGRX, BGRX, BGRA, RGBX, RGBA]),
                (SIZE, RECTANGLE, Some(RANGE), &[1920, 1080, 1, 1, 16384, 16384]),
                // Nol berarti hanya saat ada yang berubah. Yang lebih cepat dari 60 tidak akan terkirim.
                (RATE, FRACTION, Some(RANGE), &[0, 1, 0, 1, 60, 1]),
                (MAX_RATE, FRACTION, Some(RANGE), &[60, 1, 1, 1, 60, 1]),
            ]);
            // Menerima; sambung sendiri, petakan memorinya, dan jangan pindah ke sumber lain.
            let r = (lib.pw_stream_connect)(self.s.stream, 0, node, 1 | 4 | 128, &want.as_ptr(), 1);
            ensure!(r >= 0, "PipeWire menolak: {}", std::io::Error::from_raw_os_error(-r));
        }
        Ok(())
    }

    /// Menunggu gambar baru paling lama `limit`, lalu menyalinnya ke `to`.
    pub fn take(&self, to: &mut Texture, limit: Duration) -> Result<Frame> {
        let end = Instant::now() + limit;
        let mut n = self.s.now.lock().unwrap();
        loop {
            if let Some(why) = &n.over { bail!("{why}"); }
            if n.held.is_some() { break; }
            let Some(left) = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return Ok(Frame::None) };
            n = self.s.news.wait_timeout(n, left).unwrap().0;
        }
        drop(n);
        // SAFETY: kunci PipeWire mencegah penampungnya dicabut selama disalin. Urutannya selalu
        // kunci PipeWire dulu baru `now`, sama seperti di panggilan balik.
        unsafe {
            (self.lib.pw_thread_loop_lock)(self.looper);
            let (b, format) = { let mut n = self.s.now.lock().unwrap(); (n.held.take(), n.format) };
            let r = match (b, format) { (Some(b), Some(f)) => picture(b).context("gambar kosong").and_then(|p| copy(p, f, to)), _ => Ok(Frame::None) };
            if let Some(b) = b { (self.lib.pw_stream_queue_buffer)(self.s.stream, b); }
            (self.lib.pw_thread_loop_unlock)(self.looper);
            r
        }
    }
}

fn copy((px, stride): (&[u8], usize), (pixel, size): (u32, (u32, u32)), to: &mut Texture) -> Result<Frame> {
    let (line, rows) = (size.0 as usize * 4, size.1 as usize);
    ensure!(line > 0 && rows > 0 && stride >= line && px.len() >= stride * (rows - 1) + line, "ukuran gambar dari PipeWire salah");
    let resized = to.size != size;
    if resized { *to = Texture::empty(size); }
    for (from, to) in px.chunks(stride).zip(to.px.get_mut().chunks_exact_mut(line)) {
        to.copy_from_slice(&from[..line]);
        if pixel == RGBX || pixel == RGBA { for p in to.as_chunks_mut::<4>().0 { p.swap(0, 2); } }
    }
    Ok(if resized { Frame::Resized } else { Frame::New })
}

impl Drop for Stream {
    fn drop(&mut self) {
        let l = self.lib;
        // SAFETY: setelah dihentikan tidak ada panggilan balik lagi, dan tiap bagian dilepas sekali, yang terakhir dibuat lebih dulu.
        unsafe {
            if self.looper.is_null() { return; }
            (l.pw_thread_loop_stop)(self.looper);
            if !self.s.stream.is_null() { (l.pw_stream_destroy)(self.s.stream); }
            if !self.core.is_null() { (l.pw_core_disconnect)(self.core); }
            if !self.context.is_null() { (l.pw_context_destroy)(self.context); }
            (l.pw_thread_loop_destroy)(self.looper);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_read_from_the_same_shape_we_write() {
        let p = object(FORMAT, &[(1, ID, None, &[2]), (2, ID, None, &[1]), (PIXEL, ID, None, &[BGRA]), (RATE, FRACTION, None, &[0, 1]), (SIZE, RECTANGLE, Some(0), &[1366, 768])]);
        let w: Vec<u32> = p.iter().flat_map(|v| [*v as u32, (*v >> 32) as u32]).collect();
        assert_eq!(w[0] as usize, (w.len() - 2) * 4);
        assert_eq!(agreed(&w), Some((BGRA, (1366, 768))));
        assert_eq!(agreed(&w[..w.len() - 2]), None);
    }

    #[test]
    fn wide_rows_and_other_colors_become_a_tight_picture() {
        let px: Vec<u8> = (0..3 * 16).collect();
        let mut t = Texture::empty((1, 1));
        assert!(matches!(copy((&px[..40], 16), (RGBX, (2, 3)), &mut t), Ok(Frame::Resized)));
        assert_eq!(t.px.get()[..12], [2, 1, 0, 3, 6, 5, 4, 7, 18, 17, 16, 19]);
        assert!(matches!(copy((&px[..40], 16), (BGRX, (2, 3)), &mut t), Ok(Frame::New)));
        assert_eq!(t.px.get()[20..], [36, 37, 38, 39]);
        assert!(copy((&px[..39], 16), (BGRX, (2, 3)), &mut t).is_err());
    }

    #[test]
    fn events_have_the_size_pipewire_expects() {
        assert_eq!((size_of::<Events>(), size_of::<Data>(), size_of::<Hook>()), (96, 40, 48));
    }
}
