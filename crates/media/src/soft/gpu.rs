//! Gambar di RAM, untuk sistem yang videonya dikerjakan CPU.
use anyhow::{Result, ensure};

#[cfg(windows)]
pub use windows::Win32::Foundation::RECT;
/// Letak layar dalam piksel, seperti `RECT` milik Windows.
#[cfg(not(windows))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RECT { pub left: i32, pub top: i32, pub right: i32, pub bottom: i32 }

/// Tidak ada GPU yang dipilih; ada supaya kode yang memakainya sama di semua sistem.
pub struct Gpu;
impl Gpu {
    pub fn new(_: Option<()>) -> Result<Self> { Ok(Self) }
    /// Salinan pikselnya, untuk pengujian.
    pub fn read_bgra(&self, t: &Texture, _: u32, _: u32) -> Result<Vec<u8>> { Ok(t.px.get().to_vec()) }
}

/// Tempat piksel: RAM biasa, atau yang dibagi dengan server X.
pub(crate) trait Pixels: Send { fn get(&self) -> &[u8]; fn get_mut(&mut self) -> &mut [u8]; }
impl Pixels for Vec<u8> { fn get(&self) -> &[u8] { self } fn get_mut(&mut self) -> &mut [u8] { self } }

/// Piksel BGRA rapat, baris teratas lebih dulu.
pub struct Texture { pub size: (u32, u32), pub(crate) px: Box<dyn Pixels> }

impl Texture {
    pub fn empty(size: (u32, u32)) -> Self { Self { size, px: Box::new(vec![0u8; size.0 as usize * size.1 as usize * 4]) } }

    pub fn from_bgra(size: (u32, u32), px: &[u8]) -> Result<Self> {
        ensure!(px.len() == size.0 as usize * size.1 as usize * 4, "ukuran piksel salah");
        Ok(Self { size, px: Box::new(px.to_vec()) })
    }
}

#[cfg(windows)]
pub fn init_process() { crate::dpi::aware(); }
/// Dipanggil sebelum ada thread lain. Jendelanya X11 di semua desktop, tapi bila `WAYLAND_DISPLAY`
/// ada, OpenGL memilih Wayland dan menolak jendela itu.
#[cfg(not(windows))]
pub fn init_process() {
    // Diingat dulu, karena dari situ juga sesi Wayland dikenali.
    if crate::portal::wayland() {
        // SAFETY: belum ada thread lain yang membaca lingkungannya.
        unsafe { std::env::remove_var("WAYLAND_DISPLAY") };
    }
}

#[cfg(windows)]
pub fn init_thread() -> Result<()> {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    Ok(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?)
}
#[cfg(not(windows))]
pub fn init_thread() -> Result<()> { Ok(()) }
