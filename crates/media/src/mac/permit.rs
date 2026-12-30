//! Izin macOS untuk melihat dan mengendalikan layar. Hanya pengguna yang bisa
//! memberikannya, di Pengaturan Sistem.
use objc2_core_graphics::{CGPreflightPostEventAccess, CGPreflightScreenCaptureAccess, CGRequestPostEventAccess, CGRequestScreenCaptureAccess};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

type Seen = Mutex<Option<(Instant, bool)>>;

/// Ditanyakan berkali-kali tiap detik, padahal jawabannya datang dari proses lain.
fn recent(seen: &Seen, ask: fn() -> bool) -> bool {
    let mut s = seen.lock().unwrap();
    match *s {
        Some((at, ok)) if at.elapsed() < Duration::from_secs(1) => ok,
        _ => { let ok = ask(); *s = Some((Instant::now(), ok)); ok }
    }
}

pub fn screen() -> bool { static SEEN: Seen = Mutex::new(None); recent(&SEEN, || CGPreflightScreenCaptureAccess()) }
pub fn input() -> bool { static SEEN: Seen = Mutex::new(None); recent(&SEEN, || CGPreflightPostEventAccess()) }

pub fn ask_screen() { static ASKED: AtomicBool = AtomicBool::new(false); ask(&ASKED, || CGRequestScreenCaptureAccess(), "Privacy_ScreenCapture"); }
pub fn ask_input() { static ASKED: AtomicBool = AtomicBool::new(false); ask(&ASKED, || CGRequestPostEventAccess(), "Privacy_Accessibility"); }

/// macOS hanya bertanya sekali. Sesudah itu orangnya diantar ke halaman izinnya.
fn ask(asked: &AtomicBool, request: fn() -> bool, page: &str) {
    if request() || !asked.swap(true, Relaxed) { return; }
    let r = Command::new("/usr/bin/open").arg(format!("x-apple.systempreferences:com.apple.preference.security?{page}")).spawn();
    if let Err(e) = r { tracing::warn!("membuka Pengaturan Sistem: {e}"); }
}
