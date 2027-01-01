//! Di Wayland aplikasi tidak boleh melihat layar atau memakai mouse dan keyboard tanpa
//! lewat portal, yang belum didukung. Di sesi X11 keduanya langsung bisa.
use std::env::var_os;

pub fn screen() -> bool { var_os("DISPLAY").is_some() && var_os("WAYLAND_DISPLAY").is_none() && var_os("XDG_SESSION_TYPE").is_none_or(|t| t != "wayland") }
pub fn input() -> bool { screen() }
pub fn ask_screen() {}
pub fn ask_input() {}
