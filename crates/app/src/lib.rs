//! Isi aplikasi FalDesk, dipakai bersama oleh jendela utama dan baris perintah.
//! Yang hanya untuk Windows adalah sisi yang dikendalikan dan pengujiannya.
#[cfg(windows)]
pub mod bench;
pub mod control;
#[cfg(not(target_os = "android"))]
pub mod core;
#[cfg(not(target_os = "android"))]
pub mod files;
#[cfg(windows)]
pub mod host;
#[cfg(windows)]
pub mod install;
#[cfg(windows)]
mod paint;
#[cfg(not(target_os = "android"))]
pub mod session;
#[cfg(target_os = "macos")]
mod mac;
pub mod store;
pub mod trust;
#[cfg(not(target_os = "android"))]
pub mod ui;
pub mod update;
pub mod viewer;
pub mod words;

#[cfg(all(test, windows))]
mod tests;
