//! Catatan ke logcat, dengan nama `FalDesk`.
use std::ffi::{CString, c_char, c_int};
use std::io::{self, Write};
use tracing_subscriber::EnvFilter;

#[link(name = "log")]
unsafe extern "C" { fn __android_log_write(level: c_int, tag: *const c_char, text: *const c_char) -> c_int; }

const INFO: c_int = 4;

struct Logcat;

impl Write for Logcat {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let line = CString::new(b.trim_ascii_end().iter().copied().filter(|c| *c != 0).collect::<Vec<_>>())?;
        // SAFETY: kedua teks berakhir nol dan hidup selama pemanggilan.
        unsafe { __android_log_write(INFO, c"FalDesk".as_ptr(), line.as_ptr()); }
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

pub fn init() {
    let level = if cfg!(debug_assertions) { "warn,faldesk_android=debug,rf_media=debug,rf_app=debug" } else { "warn,faldesk_android=info,rf_media=info,rf_app=info" };
    let _ = tracing_subscriber::fmt().with_env_filter(EnvFilter::new(level)).with_ansi(false).without_time().with_writer(|| Logcat).try_init();
}
