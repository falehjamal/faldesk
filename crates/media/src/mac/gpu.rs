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

/// Gambar BGRA dari memori, untuk layar contoh dan pengujian.
pub(crate) fn upload_bgra((w, h): (u32, u32), px: &[u8]) -> Result<Texture> {
    let row = w as usize * 4;
    ensure!(px.len() == row * h as usize, "ukuran gambar salah");
    let mut out: *mut CVPixelBuffer = ptr::null_mut();
    // SAFETY: hasil Create dimiliki pemanggil. Alamatnya sah selama dikunci, dan
    // tiap baris memuat paling sedikit `row` byte.
    unsafe {
        let r = CVPixelBufferCreate(None, w as usize, h as usize, kCVPixelFormatType_32BGRA, None, NonNull::from(&mut out));
        let b = CFRetained::from_raw(NonNull::new(out).with_context(|| format!("gambar: {r}"))?);
        ensure!(CVPixelBufferLockBaseAddress(&b, CVPixelBufferLockFlags(0)) == 0, "gambar tidak bisa dikunci");
        let (to, stride) = (CVPixelBufferGetBaseAddress(&b).cast::<u8>(), CVPixelBufferGetBytesPerRow(&b));
        for (y, line) in px.chunks_exact(row).enumerate() { ptr::copy_nonoverlapping(line.as_ptr(), to.add(y * stride), row); }
        CVPixelBufferUnlockBaseAddress(&b, CVPixelBufferLockFlags(0));
        Ok(Texture(b))
    }
}
