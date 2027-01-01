//! Pengganti `combase.dll`, yang baru ada sejak Windows 8. Pustaka `windows` mengambil
//! beberapa fungsi COM dari sana, padahal di Windows 7 semuanya ada di `ole32.dll`.
//! Karena itu dll-nya dimuat belakangan (`.cargo/config.toml`), dan permintaannya
//! dialihkan di sini.
use std::ffi::{CStr, c_char, c_void};
use windows::Win32::Foundation::{E_NOTIMPL, HMODULE};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::core::{HRESULT, w};

/// Awal dari `DelayLoadInfo` di `delayimp.h`.
#[repr(C)]
struct Info { size: u32, entry: *const c_void, slot: *const c_void, dll: *const c_char, by_name: i32, name: *const c_char }

const BEFORE_LOAD: u32 = 1;
const NO_FUNCTION: u32 = 4;

type Hook = unsafe extern "system" fn(u32, *const Info) -> *const c_void;

unsafe extern "system" fn missing() -> HRESULT { E_NOTIMPL }

/// `BEFORE_LOAD` menjawab dll mana yang dipakai, dan `NO_FUNCTION` fungsi pengganti
/// bila dll itu tidak memilikinya.
unsafe extern "system" fn hook(what: u32, i: *const Info) -> *const c_void {
    // SAFETY: Visual C++ selalu memberi keterangan yang lengkap di kedua keadaan ini.
    unsafe {
        let Some(i) = i.as_ref() else { return std::ptr::null() };
        if !CStr::from_ptr(i.dll).to_bytes().eq_ignore_ascii_case(b"combase.dll") { return std::ptr::null(); }
        match what {
            BEFORE_LOAD => LoadLibraryW(w!("combase.dll")).or_else(|_| LoadLibraryW(w!("ole32.dll"))).unwrap_or(HMODULE::default()).0,
            NO_FUNCTION => missing as *const c_void,
            _ => std::ptr::null(),
        }
    }
}

// Nama dan letaknya ditentukan pustaka pemuat belakangan milik Visual C++.
#[unsafe(no_mangle)]
#[used]
static __pfnDliNotifyHook2: Hook = hook;
#[unsafe(no_mangle)]
#[used]
static __pfnDliFailureHook2: Hook = hook;
