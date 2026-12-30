//! Layar, video, dan input: semua yang bergantung pada sistem operasi.
//!
//! Windows bisa menjadi host dan viewer; macOS baru viewer (`mac.rs`). Di
//! Windows frame tetap di GPU dari capture sampai encoder, dan dari decoder
//! sampai layar. Objek COM-nya tidak `Send`: buat dan pakai di satu thread yang
//! sama, setelah memanggil `init_thread`.
pub mod bar;
pub mod h264;
pub mod keys;

#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub mod convert;
#[cfg(windows)]
pub mod decoder;
#[cfg(windows)]
pub mod desk;
#[cfg(windows)]
pub mod encoder;
#[cfg(windows)]
pub mod gpu;
#[cfg(windows)]
pub mod input;
#[cfg(windows)]
pub mod pick;
#[cfg(windows)]
pub mod pipeline;
#[cfg(windows)]
pub mod render;
#[cfg(windows)]
mod setup;
#[cfg(windows)]
pub mod synth;
#[cfg(windows)]
pub mod window;
#[cfg(target_os = "android")]
pub mod android;
#[cfg(target_os = "macos")]
#[path = "mac.rs"]
pub mod window;

#[cfg(windows)]
pub use setup::*;

/// Di macOS tidak ada yang perlu disiapkan, dan timernya sudah halus.
#[cfg(not(windows))]
pub fn init_process() {}
#[cfg(not(windows))]
pub struct FineTimer(());
#[cfg(not(windows))]
impl FineTimer { pub fn start() -> Self { Self(()) } }
