//! Di sesi X11 layar, mouse, dan keyboard langsung bisa dipakai. Di Wayland orang di
//! komputer ini harus mengizinkannya dulu, lewat portal desktopnya.
use crate::portal;
use std::env::var_os;

pub use portal::{KEEP, possible};

pub fn screen() -> bool { if portal::wayland() { portal::allowed().is_some() } else { var_os("DISPLAY").is_some() } }
pub fn input() -> bool { if portal::wayland() { portal::may_control() } else { screen() } }
pub fn ask_screen() { portal::ask(); }
pub fn ask_input() { portal::ask(); }
