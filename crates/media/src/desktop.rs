//! Layar mana yang sedang tampil. Halaman masuk dan pertanyaan UAC punya "desktop"
//! sendiri, yang hanya terbuka untuk proses milik sistem. Tirai layar kunci di
//! Windows 11 (jam dan gambar latar) tidak, jadi terkunci belum tentu `away`.
use std::cell::RefCell;
use windows::Win32::Foundation::{GENERIC_ALL, HANDLE};
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::core::Owned;

thread_local! {
    /// Yang sedang ditempati thread ini harus tetap terbuka.
    static HERE: RefCell<Option<Owned<HDESK>>> = const { RefCell::new(None) };
}

fn name(d: HDESK) -> Vec<u16> {
    let mut b = vec![0u16; 64];
    let _ = unsafe { GetUserObjectInformationW(HANDLE(d.0), UOI_NAME, Some(b.as_mut_ptr().cast()), 128, None) };
    b
}

fn shown(access: u32) -> windows::core::Result<Owned<HDESK>> { unsafe { Ok(Owned::new(OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(access))?)) } }

/// Yang tampil bukan desktop thread ini, jadi tidak bisa ditangkap atau diklik dari sini.
pub fn away() -> bool {
    let Ok(d) = shown(DESKTOP_READOBJECTS.0) else { return true };
    unsafe { GetThreadDesktop(GetCurrentThreadId()) }.is_ok_and(|h| name(h) != name(*d))
}

/// Memindahkan thread ini ke desktop yang sedang tampil. Hanya berhasil untuk
/// proses milik sistem, dan selama thread ini tidak punya jendela.
pub fn follow() {
    if !away() { return; }
    let Ok(d) = shown(GENERIC_ALL.0) else { return };
    match unsafe { SetThreadDesktop(*d) } { Ok(()) => HERE.set(Some(d)), Err(e) => tracing::debug!("pindah desktop: {e}") }
}
