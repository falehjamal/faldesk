//! Isi aplikasi FalDesk, dipakai bersama oleh jendela utama dan baris perintah.
//! Android hanya mengendalikan, dan punya antarmukanya sendiri.
#[cfg(windows)]
#[cfg_attr(soft, path = "agent_none.rs")]
pub mod agent;
#[cfg(any(windows, soft))]
pub mod bench;
pub mod clip;
pub mod control;
#[cfg(not(target_os = "android"))]
pub mod core;
pub mod files;
#[cfg(not(target_os = "android"))]
pub mod host;
#[cfg(windows)]
pub mod install;
#[cfg(any(windows, soft))]
mod paint;
#[cfg(windows)]
pub mod service;
#[cfg(not(target_os = "android"))]
pub mod session;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
mod mac;
pub mod store;
pub mod trust;
#[cfg(not(target_os = "android"))]
pub mod ui;
pub mod update;
pub mod viewer;
pub mod wake;
pub mod words;

#[cfg(all(test, not(target_os = "android")))]
mod tests;
