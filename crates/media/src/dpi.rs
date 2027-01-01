//! Ketajaman tampilan. Di Windows 7 dan 8 fungsinya belum ada, jadi di FalDesk untuk
//! Windows 7 dicari saat berjalan; menautkannya langsung membuat exe-nya gagal dibuka.
#[cfg(not(soft))]
pub use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
#[cfg(soft)]
pub use old::*;

/// Koordinat dalam piksel asli.
#[cfg(not(soft))]
pub fn aware() {
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    unsafe { let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2); }
}

#[cfg(soft)]
mod old {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, LOGPIXELSY, ReleaseDC};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::UI::WindowsAndMessaging::{AdjustWindowRectEx, SetProcessDPIAware, WINDOW_EX_STYLE, WINDOW_STYLE};
    use windows::core::{PCSTR, s, w};

    /// Alamat fungsi di user32, atau `None` bila Windows-nya belum punya.
    fn find(name: PCSTR) -> Option<unsafe extern "system" fn() -> isize> { unsafe { GetProcAddress(GetModuleHandleW(w!("user32.dll")).ok()?, name) } }

    pub fn aware() {
        // SAFETY: tanda tangannya `BOOL SetProcessDpiAwarenessContext(HANDLE)`; -4 berarti per monitor, versi 2.
        let done = find(s!("SetProcessDpiAwarenessContext")).is_some_and(|f| unsafe { std::mem::transmute::<_, unsafe extern "system" fn(isize) -> i32>(f)(-4) } != 0);
        if !done { unsafe { let _ = SetProcessDPIAware(); } }
    }

    #[allow(non_snake_case)]
    pub unsafe fn GetDpiForWindow(hwnd: HWND) -> u32 {
        // SAFETY: tanda tangannya `UINT GetDpiForWindow(HWND)`.
        match find(s!("GetDpiForWindow")) { Some(f) => unsafe { std::mem::transmute::<_, unsafe extern "system" fn(HWND) -> u32>(f)(hwnd) }, None => unsafe { GetDpiForSystem() } }
    }

    /// Sebelum Windows 8.1 semua monitor memakai angka yang sama.
    #[allow(non_snake_case)]
    pub unsafe fn GetDpiForSystem() -> u32 {
        unsafe {
            let dc = GetDC(None);
            let dpi = GetDeviceCaps(Some(dc), LOGPIXELSY);
            ReleaseDC(None, dc);
            dpi.max(96) as u32
        }
    }

    #[allow(non_snake_case)]
    pub unsafe fn AdjustWindowRectExForDpi(r: *mut RECT, style: WINDOW_STYLE, menu: bool, ex: WINDOW_EX_STYLE, dpi: u32) -> windows::core::Result<()> {
        type Newer = unsafe extern "system" fn(*mut RECT, u32, i32, u32, u32) -> i32;
        if let Some(f) = find(s!("AdjustWindowRectExForDpi")) {
            // SAFETY: `Newer` adalah tanda tangan fungsi itu.
            if unsafe { std::mem::transmute::<_, Newer>(f)(r, style.0, menu as i32, ex.0, dpi) } != 0 { return Ok(()); }
        }
        unsafe { AdjustWindowRectEx(r, style, menu, ex) }
    }
}
