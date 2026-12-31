//! Layar, video, dan input: semua yang bergantung pada sistem operasi.
//!
//! Windows dan macOS bisa menjadi host dan viewer, dengan nama modul yang sama
//! untuk keperluan yang sama; yang untuk macOS ada di `mac/`. Android hanya
//! viewer. Frame tetap di GPU dari capture sampai encoder, dan dari decoder
//! sampai layar. Di Windows objek COM-nya tidak `Send`: buat dan pakai di satu
//! thread yang sama, setelah memanggil `init_thread`.
pub mod bar;
pub mod h264;
pub mod keys;

#[cfg(target_os = "android")]
pub mod android;

#[cfg(any(windows, target_os = "macos"))]
pub mod awake;
#[cfg(any(windows, target_os = "macos"))]
#[cfg_attr(target_os = "macos", path = "mac/capture.rs")]
pub mod capture;
#[cfg(any(windows, target_os = "macos"))]
pub mod clip;
#[cfg(any(windows, target_os = "macos"))]
#[cfg_attr(target_os = "macos", path = "mac/gpu.rs")]
pub mod gpu;
#[cfg(any(windows, target_os = "macos"))]
#[cfg_attr(target_os = "macos", path = "mac/input.rs")]
pub mod input;
#[cfg(any(windows, target_os = "macos"))]
#[cfg_attr(target_os = "macos", path = "mac/pick.rs")]
pub mod pick;
#[cfg(any(windows, target_os = "macos"))]
#[cfg_attr(target_os = "macos", path = "mac/pipeline.rs")]
pub mod pipeline;
#[cfg(any(windows, target_os = "macos"))]
pub mod synth;
#[cfg(any(windows, target_os = "macos"))]
#[cfg_attr(target_os = "macos", path = "mac/window.rs")]
pub mod window;

#[cfg(target_os = "macos")]
#[path = "mac/permit.rs"]
pub mod permit;
/// Windows tidak meminta izin untuk ini.
#[cfg(windows)]
pub mod permit {
    pub fn screen() -> bool { true }
    pub fn input() -> bool { true }
    pub fn ask_screen() {}
    pub fn ask_input() {}
}

#[cfg(windows)]
pub mod convert;
#[cfg(windows)]
pub mod cover;
/// Di Mac belum ada layar hitam.
#[cfg(target_os = "macos")]
pub mod cover {
    pub struct Cover(());
    pub fn possible() -> bool { false }
    impl Cover { pub fn new(_: &str, _: impl Fn() + Send + 'static) -> anyhow::Result<Self> { anyhow::bail!("belum ada di Mac") } }
}
#[cfg(windows)]
pub mod decoder;
#[cfg(windows)]
pub mod desk;
#[cfg(windows)]
pub mod desktop;
#[cfg(windows)]
pub mod encoder;
#[cfg(windows)]
pub mod render;
#[cfg(windows)]
mod setup;
#[cfg(windows)]
pub mod share;

#[cfg(target_os = "macos")]
pub use gpu::{RECT, Texture, init_process, init_thread};
#[cfg(windows)]
pub use setup::*;

/// Timer di luar Windows sudah halus.
#[cfg(not(windows))]
pub struct FineTimer(());
#[cfg(not(windows))]
impl FineTimer { pub fn start() -> Self { Self(()) } }
