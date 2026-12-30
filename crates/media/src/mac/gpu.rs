//! Persiapan proses, dan gambar yang tetap di GPU: `CVPixelBuffer` dari tangkapan
//! layar langsung dibaca encoder tanpa disalin.
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::CFRetained;
use objc2_core_video::*;
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
use std::ptr::{self, NonNull};

/// Letak layar dalam titik, seperti `RECT` milik Windows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RECT { pub left: i32, pub top: i32, pub right: i32, pub bottom: i32 }

/// Di macOS pemilihan GPU urusan sistem.
pub struct Gpu;

pub struct Texture(pub(crate) CFRetained<CVPixelBuffer>);
// SAFETY: rujukannya boleh dipegang dan dilepas dari thread mana pun, dan isinya
// tidak diubah lagi setelah dibagikan.
unsafe impl Send for Texture {}
unsafe impl Sync for Texture {}

/// Tanpa ini macOS menidurkan aplikasi yang jendelanya tidak terlihat, padahal
/// Mac ini harus tetap bisa dikendalikan. Mac-nya sendiri tetap boleh tidur.
pub fn init_process() {
    let awake = NSProcessInfo::processInfo().beginActivityWithOptions_reason(NSActivityOptions::UserInitiatedAllowingIdleSystemSleep, &NSString::from_str("Menerima koneksi"));
    // Berlaku sampai aplikasinya ditutup.
    std::mem::forget(awake);
}

pub fn init_thread() -> Result<()> { Ok(()) }

/// Gambar abu-abu dari memori, untuk layar contoh dan pengujian. Masuknya BGRA,
/// jadinya NV12 rentang terbatas: bentuk yang sama dengan tangkapan layar.
pub(crate) fn upload_gray((w, h): (u32, u32), px: &[u8]) -> Result<Texture> {
    let (w, h) = (w as usize, h as usize);
    ensure!(px.len() == w * h * 4 && w % 2 == 0 && h % 2 == 0, "ukuran gambar salah");
    let mut out: *mut CVPixelBuffer = ptr::null_mut();
    // SAFETY: hasil Create dimiliki pemanggil. Alamatnya sah selama dikunci; bidang
    // pertama memuat `h` baris `w` byte, dan yang kedua separuh barisnya.
    unsafe {
        let r = CVPixelBufferCreate(None, w, h, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, None, NonNull::from(&mut out));
        let b = CFRetained::from_raw(NonNull::new(out).with_context(|| format!("gambar: {r}"))?);
        ensure!(CVPixelBufferLockBaseAddress(&b, CVPixelBufferLockFlags(0)) == 0, "gambar tidak bisa dikunci");
        let row = |plane, y| std::slice::from_raw_parts_mut(CVPixelBufferGetBaseAddressOfPlane(&b, plane).cast::<u8>().add(y * CVPixelBufferGetBytesPerRowOfPlane(&b, plane)), w);
        for (y, line) in px.chunks_exact(w * 4).enumerate() { for (to, from) in row(0, y).iter_mut().zip(line.chunks_exact(4)) { *to = (16 + (from[1] as u32 * 219 + 127) / 255) as u8; } }
        for y in 0..h / 2 { row(1, y).fill(128); }
        CVPixelBufferUnlockBaseAddress(&b, CVPixelBufferLockFlags(0));
        Ok(Texture(b))
    }
}
