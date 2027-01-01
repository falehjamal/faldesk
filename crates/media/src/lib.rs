//! Layar, video, dan input: semua yang bergantung pada sistem operasi.
//!
//! Windows, macOS, dan Linux bisa menjadi host dan viewer, dengan nama modul yang
//! sama untuk keperluan yang sama; yang khusus ada di `mac/`, `linux/`, dan `win7/`.
//! Android hanya viewer. Di Linux dan Windows 7 video dikerjakan CPU (`soft/`).
//! Di sistem lain frame tetap di GPU dari capture sampai encoder, dan dari decoder
//! sampai layar. Di Windows objek COM-nya tidak `Send`: buat dan pakai di satu
//! thread yang sama, setelah memanggil `init_thread`.
pub mod bar;
pub mod h264;
pub mod keys;

#[cfg(target_os = "android")]
pub mod android;

#[cfg(not(target_os = "android"))]
pub mod awake;
#[cfg(not(target_os = "android"))]
#[cfg_attr(target_os = "macos", path = "mac/capture.rs")]
#[cfg_attr(target_os = "linux", path = "linux/capture.rs")]
#[cfg_attr(all(windows, soft), path = "win7/capture.rs")]
pub mod capture;
#[cfg(not(target_os = "android"))]
pub mod clip;
#[cfg(not(target_os = "android"))]
#[cfg_attr(target_os = "macos", path = "mac/gpu.rs")]
#[cfg_attr(soft, path = "soft/gpu.rs")]
pub mod gpu;
#[cfg(not(target_os = "android"))]
#[cfg_attr(target_os = "macos", path = "mac/input.rs")]
#[cfg_attr(target_os = "linux", path = "linux/input.rs")]
pub mod input;
#[cfg(not(target_os = "android"))]
#[cfg_attr(target_os = "macos", path = "mac/pick.rs")]
#[cfg_attr(target_os = "linux", path = "linux/pick.rs")]
pub mod pick;
#[cfg(not(target_os = "android"))]
#[cfg_attr(target_os = "macos", path = "mac/pipeline.rs")]
#[cfg_attr(soft, path = "soft/pipeline.rs")]
pub mod pipeline;
#[cfg(not(target_os = "android"))]
pub mod synth;
#[cfg(not(target_os = "android"))]
#[cfg_attr(target_os = "macos", path = "mac/window.rs")]
#[cfg_attr(target_os = "linux", path = "linux/window.rs")]
pub mod window;

#[cfg(target_os = "macos")]
#[path = "mac/permit.rs"]
pub mod permit;
#[cfg(target_os = "linux")]
#[path = "linux/permit.rs"]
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
pub mod cover;
/// Di Mac dan Linux belum ada layar hitam.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod cover {
    pub struct Cover(());
    pub fn possible() -> bool { false }
    impl Cover { pub fn new(_: &str, _: impl Fn() + Send + 'static) -> anyhow::Result<Self> { anyhow::bail!("belum ada di sistem ini") } }
}
#[cfg(windows)]
pub mod desk;
#[cfg(windows)]
pub mod desktop;
#[cfg(windows)]
mod dpi;
#[cfg(windows)]
mod timer;

#[cfg(all(target_vendor = "win7", target_env = "msvc"))]
#[path = "win7/older.rs"]
mod older;
#[cfg(target_os = "linux")]
#[path = "linux/draw.rs"]
mod draw;
#[cfg(target_os = "linux")]
#[path = "linux/font.rs"]
pub mod font;
#[cfg(target_os = "linux")]
#[path = "linux/pipe.rs"]
mod pipe;
#[cfg(target_os = "linux")]
#[path = "linux/portal.rs"]
mod portal;
#[cfg(target_os = "linux")]
#[path = "linux/x11.rs"]
mod x11;

// Windows 10 dan 11: video tetap di GPU.
#[cfg(all(windows, not(soft)))]
pub mod convert;
#[cfg(all(windows, not(soft)))]
pub mod encoder;
#[cfg(all(windows, not(soft)))]
mod setup;
#[cfg(all(windows, not(soft)))]
pub mod share;

// Linux dan Windows 7: video dikerjakan CPU.
#[cfg(soft)]
#[path = "soft/color.rs"]
pub mod color;
#[cfg(soft)]
#[path = "soft/view.rs"]
pub mod view;
#[cfg(any(windows, soft))]
#[cfg_attr(soft, path = "soft/decoder.rs")]
pub mod decoder;
#[cfg(any(windows, soft))]
#[cfg_attr(target_os = "linux", path = "linux/render.rs")]
#[cfg_attr(all(windows, soft), path = "win7/render.rs")]
pub mod render;

#[cfg(any(target_os = "macos", soft))]
pub use gpu::{RECT, Texture, init_process, init_thread};
#[cfg(all(windows, not(soft)))]
pub use setup::*;
#[cfg(windows)]
pub use timer::FineTimer;

/// Timer di luar Windows sudah halus.
#[cfg(not(windows))]
pub struct FineTimer(());
#[cfg(not(windows))]
impl FineTimer { pub fn start() -> Self { Self(()) } }
