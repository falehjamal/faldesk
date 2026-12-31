//! Layar hitam untuk privasi: jendela hitam di semua monitor PC yang dikendalikan,
//! yang tidak ikut tertangkap dan ditembus klik, jadi sesinya berjalan seperti biasa.
//!
//! Hanya jendela biasa yang bisa ditutupi. Menu Start dan pemberitahuan Windows
//! digambar di lapisan yang lebih tinggi, yang hanya terbuka untuk aplikasi
//! bertanda tangan atau Windows service.
use crate::window::{Fonts, paint, px, rgb, run, text, width};
use anyhow::{Context, Result};
use std::cell::Cell;
use std::sync::{OnceLock, mpsc};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// Menjaga supaya tetap paling atas bila ada yang naik tanpa kabar.
const TICK: usize = 1;
const FAINT: COLORREF = rgb(120, 124, 132);

/// Selama nilai ini hidup, monitor PC ini hitam.
pub struct Cover(isize);

impl Drop for Cover { fn drop(&mut self) { unsafe { let _ = PostMessageW(Some(HWND(self.0 as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)); } } }

/// Windows 10 sebelum versi 2004 akan mengirim layar hitamnya ke sesi.
pub fn possible() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| {
        let mut b = [0u16; 16];
        let mut len = size_of_val(&b) as u32;
        let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"), w!("CurrentBuildNumber"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr().cast()), Some(&mut len)) };
        r.is_ok() && String::from_utf16_lossy(&b).trim_end_matches('\0').parse().is_ok_and(|n: u32| n >= 19041)
    })
}

impl Cover {
    /// `who`: yang menghitamkannya, ditulis di layar. `locked` dipanggil saat orang di PC ini menguncinya.
    pub fn new(who: &str, locked: impl Fn() + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let who = who.to_string();
        std::thread::Builder::new().name("penutup".into()).spawn(move || {
            let made = unsafe { create(who, Box::new(locked)) };
            let ok = made.is_ok();
            let _ = tx.send(made);
            if ok { run(); }
        })?;
        Ok(Self(rx.recv().context("thread penutup berhenti")??))
    }
}

struct State { who: String, locked: Box<dyn Fn()>, hooks: [HWINEVENTHOOK; 2] }

thread_local! {
    /// Untuk kabar dari Windows, yang tidak membawa penunjuk apa pun.
    static MINE: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

unsafe fn create(who: String, locked: Box<dyn Fn()>) -> Result<isize> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance, lpszClassName: w!("faldesk-cover"), ..Default::default() };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, class.lpszClassName, None, WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)?;
        // Belum tampil sebelum pasti tidak ikut tertangkap.
        let ready = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).and_then(|_| SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)).and_then(|_| WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION));
        if let Err(e) = ready { let _ = DestroyWindow(hwnd); return Err(e).context("menyiapkan layar hitam"); }
        MINE.set(hwnd);
        let hook = |from, to| SetWinEventHook(from, to, None, Some(appeared), 0, 0, WINEVENT_OUTOFCONTEXT);
        let hooks = [hook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MENUPOPUPSTART), hook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW)];
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(State { who, locked, hooks })) as isize);
        SetTimer(Some(hwnd), TICK, 1000, None);
        spread(hwnd);
        Ok(hwnd.0 as isize)
    }
}

/// Menutupi semua monitor.
unsafe fn spread(hwnd: HWND) {
    unsafe {
        let [x, y, w, h] = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|m| GetSystemMetrics(m));
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// Menu, tooltip, dan jendela lain yang selalu di atas muncul di atas penutup, jadi penutupnya dinaikkan lagi.
unsafe extern "system" fn appeared(_: HWINEVENTHOOK, _: u32, _: HWND, object: i32, child: i32, _: u32, _: u32) {
    if (object == OBJID_WINDOW.0 || object == OBJID_CLIENT.0) && child == 0 { unsafe { rise(MINE.get()) }; }
}

unsafe fn rise(hwnd: HWND) {
    unsafe {
        let mut above = hwnd;
        while let Ok(w) = GetWindow(above, GW_HWNDPREV) {
            above = w;
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(w, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
            if cloaked == 0 && IsWindowVisible(w).as_bool() {
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                return;
            }
        }
    }
}

impl State {
    /// Tulisan redup di tengah monitor utama, supaya PC-nya tidak dikira rusak lalu dimatikan paksa.
    unsafe fn draw(&self, dc: HDC, w: i32, h: i32) {
        unsafe {
            let _ = PatBlt(dc, 0, 0, w, h, BLACKNESS);
            let d = GetDpiForSystem();
            let (f, left, top) = (Fonts::new(d), -GetSystemMetrics(SM_XVIRTUALSCREEN), -GetSystemMetrics(SM_YVIRTUALSCREEN));
            let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            let lines = [
                (f.big, "Layar PC ini sengaja dihitamkan".to_string()),
                (f.text, format!("{} sedang memakainya dari jauh lewat FalDesk. PC ini tetap bekerja, jadi jangan dimatikan.", self.who)),
                (f.text, "Untuk memakainya di sini, tekan Windows+L. Sesinya berakhir dan PC ini terkunci.".into()),
            ];
            let mut y = top + sh / 2 - px(45, d);
            for (font, s) in lines {
                let x = left + ((sw - width(dc, font, &s)) / 2).max(0);
                text(dc, font, &s, x, RECT { left, top: y, right: left + sw, bottom: y + px(30, d) }, FAINT);
                y += px(30, d);
            }
            f.free();
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        let Some(s) = ptr.as_ref() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        match msg {
            WM_PAINT => {
                let mut c = RECT::default();
                let _ = GetClientRect(hwnd, &mut c);
                paint(hwnd, c.bottom, |dc, w| s.draw(dc, w, c.bottom));
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_DISPLAYCHANGE => spread(hwnd),
            WM_TIMER => rise(hwnd),
            // Layar kunci sudah melindungi isinya.
            WM_WTSSESSION_CHANGE => if wp.0 as u32 == WTS_SESSION_LOCK { (s.locked)(); },
            WM_CLOSE => { let _ = DestroyWindow(hwnd); }
            WM_DESTROY => {
                for h in s.hooks { let _ = UnhookWinEvent(h); }
                let _ = WTSUnRegisterSessionNotification(hwnd);
                PostQuitMessage(0);
            }
            WM_NCDESTROY => { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0); drop(Box::from_raw(ptr)); }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}
