//! Jendela sesi dengan Win32 langsung: ringan, dan memberi scancode fisik.
//! Bingkai berisi bilah kontrol di atas, dan jendela anak untuk video.
//!
//! Prosedur jendela bisa dipanggil ulang di tengah panggilannya sendiri
//! (misalnya `SetWindowPos` memicu `WM_SIZE`), jadi semua status memakai `Cell`.
use crate::bar::to_host;
pub use crate::bar::{Act, Bar, Click, Moving, Tone, VideoSize, Wish};
use anyhow::Result;
use rf_proto::msg::{Button, Input};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

/// Handle berupa angka supaya bisa dibagi antar thread.
#[derive(Debug, Clone, Copy)]
pub struct Window { frame: isize, pub video: isize }

const REFRESH: u32 = WM_APP + 1;
/// Dikirim jendela video saat layar penuh; `lparam` posisi y kursor.
const EDGE: u32 = WM_APP + 2;
pub(crate) const WM_MOUSELEAVE: u32 = 0x02A3;
/// Sesinya sudah berakhir, jadi jendela ditutup tanpa bertanya.
const ENDED: u32 = WM_APP + 3;
const HIDE_TIMER: usize = 1;

impl Window {
    pub fn refresh(&self) { self.post(REFRESH); }
    pub fn close(&self) { self.post(ENDED); }
    fn post(&self, m: u32) { unsafe { let _ = PostMessageW(Some(HWND(self.frame as *mut _)), m, WPARAM(0), LPARAM(0)); } }
}

/// Membuat jendela seukuran video bila muat; harus di thread yang kemudian
/// memanggil [`run`].
pub fn create(title: &str, size: (u32, u32), bar: Bar, video: VideoSize, send: impl Fn(Input) + 'static, click: impl Fn(Click) + Send + Sync + 'static) -> Result<Window> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let arrow = LoadCursorW(None, IDC_ARROW)?;
        // Icon aplikasi, bila exe-nya punya.
        let icon = LoadIconW(Some(instance), PCWSTR(1 as *const u16)).unwrap_or_default();
        let frame_class = WNDCLASSW { lpfnWndProc: Some(frame_proc), hInstance: instance, lpszClassName: w!("faldesk-session"), hCursor: arrow, hIcon: icon, ..Default::default() };
        let video_class = WNDCLASSW {
            lpfnWndProc: Some(video_proc), hInstance: instance, lpszClassName: w!("faldesk-video"), hCursor: arrow,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0), ..Default::default()
        };
        // Gagal bila sudah terdaftar oleh sesi sebelumnya, dan itu tidak apa-apa.
        RegisterClassW(&frame_class);
        RegisterClassW(&video_class);
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
        let frame = CreateWindowExW(WINDOW_EX_STYLE(0), frame_class.lpszClassName, &HSTRING::from(title), style,
            CW_USEDEFAULT, CW_USEDEFAULT, 1280, 760, None, None, Some(instance), None)?;
        let child = CreateWindowExW(WINDOW_EX_STYLE(0), video_class.lpszClassName, None, WS_CHILD | WS_VISIBLE, 0, 0, 0, 0, Some(frame), None, Some(instance), None)?;
        let full = Arc::new(AtomicU64::new(0));
        SetWindowLongPtrW(child, GWLP_USERDATA, Box::into_raw(Box::new(Video { size: video, buttons: Cell::new(0), full: full.clone(), send: Box::new(send) })) as isize);
        let dpi = GetDpiForWindow(frame);
        let f = Frame {
            bar, video: child, full, saved: Cell::new(None), shown: Cell::new(true), hover: Cell::new(None), pressed: Cell::new(None),
            hits: Cell::new([RECT::default(); 4]), click: Arc::new(click), busy: Cell::new(false), dpi: Cell::new(dpi), fonts: Cell::new(Fonts::new(dpi)),
        };
        SetWindowLongPtrW(frame, GWLP_USERDATA, Box::into_raw(Box::new(f)) as isize);
        let (dark, color) = (1i32, BACK.0);
        let _ = DwmSetWindowAttribute(frame, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
        let _ = DwmSetWindowAttribute(frame, DWMWA_CAPTION_COLOR, (&raw const color).cast(), 4);
        place(frame, size, style, dpi)?;
        let _ = ShowWindow(frame, SW_SHOW);
        let _ = SetForegroundWindow(frame);
        let _ = SetFocus(Some(child));
        Ok(Window { frame: frame.0 as isize, video: child.0 as isize })
    }
}

/// Di tengah area kerja, serasio video, paling besar 88% layar.
unsafe fn place(frame: HWND, (w, h): (u32, u32), style: WINDOW_STYLE, dpi: u32) -> Result<()> {
    unsafe {
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(frame, MONITOR_DEFAULTTONEAREST), &mut m);
        let area = m.rcWork;
        let mut edge = RECT::default();
        AdjustWindowRectExForDpi(&mut edge, style, false, WINDOW_EX_STYLE(0), dpi)?;
        let (ex, ey) = (edge.right - edge.left, edge.bottom - edge.top + px(BAR, dpi));
        let (aw, ah) = (area.right - area.left, area.bottom - area.top);
        let k = 1f64.min((aw as f64 * 0.88 - ex as f64) / w as f64).min((ah as f64 * 0.88 - ey as f64) / h as f64);
        let (ww, wh) = ((w as f64 * k) as i32 + ex, (h as f64 * k) as i32 + ey);
        SetWindowPos(frame, None, area.left + (aw - ww) / 2, area.top + (ah - wh) / 2, ww, wh, SWP_NOZORDER)?;
    }
    Ok(())
}

/// Menjalankan jendela di thread ini sampai ditutup.
pub fn run() {
    let mut m = MSG::default();
    // Tanpa TranslateMessage: teks dibentuk di host dari scancode.
    while unsafe { GetMessageW(&mut m, None, 0, 0) }.0 > 0 { unsafe { DispatchMessageW(&m) }; }
}

/// Penanda bahwa aplikasi sedang terbuka.
fn only(title: &str) -> HSTRING { format!("Local\\{title}-tunggal").into() }

/// Kelas jendela `winit`; tanpa ini jendela Explorer berjudul sama ikut cocok.
fn find(title: &str) -> windows::core::Result<HWND> { unsafe { FindWindowW(w!("Window Class"), &HSTRING::from(title)) } }

/// Meminta FalDesk lain dengan judul itu berhenti. `false` bila ia tetap terbuka,
/// misalnya karena pengguna memilih mempertahankan sesinya.
pub fn close_other(title: &str) -> bool {
    unsafe {
        // Versi sebelum ada ikon baki berhenti saat jendelanya ditutup.
        if !crate::desk::tell_other(title, crate::desk::QUIT) && let Ok(w) = find(title) { let _ = PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0)); }
        for _ in 0..50 {
            match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &only(title)) { Ok(m) => { let _ = CloseHandle(m); } Err(_) => return true }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    false
}

/// `false` bila aplikasi sudah terbuka; jendelanya dimunculkan ke depan.
pub fn first_instance(title: &str) -> bool {
    unsafe {
        // Sengaja tidak ditutup: penanda ini hidup selama prosesnya.
        let made = CreateMutexW(None, false, &only(title));
        if made.is_err() || GetLastError() != ERROR_ALREADY_EXISTS { return true; }
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if crate::desk::tell_other(title, crate::desk::OPEN) { return false; }
        if let Ok(w) = find(title) {
            if IsIconic(w).as_bool() { let _ = ShowWindow(w, SW_RESTORE); }
            let _ = SetForegroundWindow(w);
        }
        false
    }
}

pub fn alert(title: &str, text: &str) { unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(title), MB_OK | MB_ICONERROR); } }

/// `true` bila dijawab OK.
pub fn confirm(title: &str, text: &str) -> bool { unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(title), MB_OKCANCEL | MB_ICONQUESTION) == IDOK } }

// ---------------------------------------------------------------- bingkai

/// Tinggi bilah dalam piksel 96 dpi.
const BAR: i32 = 44;
pub(crate) const fn rgb(r: u32, g: u32, b: u32) -> COLORREF { COLORREF(r | g << 8 | b << 16) }
pub(crate) const BACK: COLORREF = rgb(22, 24, 29);
pub(crate) const HOVER: COLORREF = rgb(43, 47, 56);
pub(crate) const DOWN: COLORREF = rgb(55, 60, 71);
pub(crate) const TEXT: COLORREF = rgb(241, 242, 244);
pub(crate) const DIM: COLORREF = rgb(163, 169, 181);
pub(crate) const GOOD: COLORREF = rgb(60, 203, 127);
const WARN: COLORREF = rgb(240, 162, 59);
pub(crate) const END: COLORREF = rgb(196, 49, 46);

pub(crate) fn px(v: i32, dpi: u32) -> i32 { v * dpi as i32 / 96 }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit { Full, End, File, Act }
const HITS: [Hit; 4] = [Hit::Full, Hit::End, Hit::File, Hit::Act];

#[derive(Clone, Copy)]
pub(crate) struct Fonts { pub text: HFONT, pub bold: HFONT, pub big: HFONT, pub icon: HFONT }

impl Fonts {
    pub fn new(dpi: u32) -> Self {
        let make = |size, weight, face: PCWSTR| unsafe {
            CreateFontW(-px(size, dpi), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, face)
        };
        // Windows 11 memakai Fluent, Windows 10 masih MDL2; kode ikonnya sama.
        let icons = if std::path::Path::new(r"C:\Windows\Fonts\SegoeIcons.ttf").exists() { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") };
        Self { text: make(13, 400, w!("Segoe UI")), bold: make(13, 600, w!("Segoe UI")), big: make(18, 600, w!("Segoe UI")), icon: make(13, 400, icons) }
    }

    pub fn free(self) { for f in [self.text, self.bold, self.big, self.icon] { unsafe { let _ = DeleteObject(f.into()); } } }
}

struct Frame {
    bar: Bar,
    video: HWND,
    /// 1 saat layar penuh; dibaca jendela video.
    full: Arc<AtomicU64>,
    saved: Cell<Option<WINDOWPLACEMENT>>,
    shown: Cell<bool>,
    hover: Cell<Option<Hit>>,
    pressed: Cell<Option<Hit>>,
    hits: Cell<[RECT; 4]>,
    click: Arc<dyn Fn(Click) + Send + Sync>,
    /// Transfer file sedang berjalan.
    busy: Cell<bool>,
    dpi: Cell<u32>,
    fonts: Cell<Fonts>,
}

impl Frame {
    fn is_full(&self) -> bool { self.full.load(Relaxed) == 1 }
    fn height(&self) -> i32 { if self.shown.get() { px(BAR, self.dpi.get()) } else { 0 } }

    unsafe fn layout(&self, hwnd: HWND) {
        unsafe {
            let mut c = RECT::default();
            let _ = GetClientRect(hwnd, &mut c);
            let top = self.height();
            let _ = SetWindowPos(self.video, None, 0, top, c.right, (c.bottom - top).max(0), SWP_NOZORDER | SWP_NOACTIVATE);
            self.redraw(hwnd);
        }
    }

    unsafe fn redraw(&self, hwnd: HWND) {
        let mut c = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut c);
            c.bottom = self.height();
            let _ = InvalidateRect(Some(hwnd), Some(&c), false);
        }
    }

    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let at = self.hits.get();
        HITS.into_iter().find(|h| { let r = at[*h as usize]; (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y) })
    }

    /// Bilah yang tersembunyi di layar penuh dimunculkan sebentar, supaya kabarnya terlihat.
    unsafe fn peek(&self, hwnd: HWND, ms: u32) {
        if !self.is_full() { return; }
        unsafe {
            if !self.shown.replace(true) { self.layout(hwnd); }
            SetTimer(Some(hwnd), HIDE_TIMER, ms, None);
        }
    }

    unsafe fn file_menu(&self, hwnd: HWND) {
        let r = self.hits.get()[Hit::File as usize];
        unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let add = |id, s: PCWSTR| { let _ = AppendMenuW(m, MF_STRING, id, s); };
            add(1, w!("Kirim file..."));
            add(2, w!("Kirim folder..."));
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            add(3, w!("Ambil file dari PC itu..."));
            add(4, w!("Ambil folder dari PC itu..."));
            let mut p = POINT { x: r.left, y: r.bottom };
            let _ = ClientToScreen(hwnd, &mut p);
            let picked = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, None, hwnd, None).0;
            let _ = DestroyMenu(m);
            let click = self.click.clone();
            match picked {
                1 | 2 => crate::pick::choose_then(hwnd.0 as isize, picked == 2, "Kirim ke PC tujuan", move |p| click(Click::Wish(Wish::Send(p)))),
                3 | 4 => click(Click::Wish(Wish::Fetch { folder: picked == 4 })),
                _ => {}
            }
            let _ = SetFocus(Some(self.video));
        }
    }

    unsafe fn toggle_full(&self, hwnd: HWND) {
        unsafe {
            if let Some(p) = self.saved.take() {
                self.full.store(0, Relaxed);
                self.shown.set(true);
                let _ = KillTimer(Some(hwnd), HIDE_TIMER);
                SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | WS_VISIBLE).0 as isize);
                let _ = SetWindowPlacement(hwnd, &p);
                let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
            } else {
                let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(hwnd, &mut p);
                self.saved.set(Some(p));
                self.full.store(1, Relaxed);
                let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut m);
                let r = m.rcMonitor;
                SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_CLIPCHILDREN | WS_VISIBLE).0 as isize);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_FRAMECHANGED);
                // Tetap terlihat sebentar supaya orang tahu bilahnya ada di atas.
                SetTimer(Some(hwnd), HIDE_TIMER, 2500, None);
            }
            self.layout(hwnd);
            let _ = SetFocus(Some(self.video));
        }
    }

    unsafe fn maybe_hide(&self, hwnd: HWND) {
        unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(hwnd, &mut p);
            if (0..=self.height()).contains(&p.y) { SetTimer(Some(hwnd), HIDE_TIMER, 700, None); return; }
            let _ = KillTimer(Some(hwnd), HIDE_TIMER);
            if self.is_full() { self.shown.set(false); self.hover.set(None); self.layout(hwnd); }
        }
    }

    unsafe fn draw(&self, dc: HDC, w: i32, h: i32) {
        unsafe {
            let (d, f) = (self.dpi.get(), self.fonts.get());
            let p = |v| px(v, d);
            fill(dc, RECT { left: 0, top: 0, right: w, bottom: h }, BACK);

            // Kanan: tombol. Di jendela sempit cukup ikonnya.
            let i = self.bar.0.lock().unwrap();
            let wide = w >= p(620);
            let labels = [
                (Hit::End, "\u{E711}", "Putuskan"),
                (Hit::Full, if self.is_full() { "\u{E73F}" } else { "\u{E740}" }, if self.is_full() { "Keluar layar penuh" } else { "Layar penuh" }),
                (Hit::File, "\u{E8A5}", "File"),
            ];
            let (mut right, mut hits) = (w - p(8), [RECT::default(); 4]);
            for (hit, icon, label) in labels {
                if hit == Hit::File && !i.files { continue; }
                let tw = if wide { width(dc, f.text, label) + p(8) } else { 0 };
                let r = RECT { left: right - tw - p(37), top: p(6), right, bottom: h - p(6) };
                let (hot, down) = (self.hover.get() == Some(hit), self.pressed.get() == Some(hit));
                if hot || down { round(dc, r, p(6), if hit == Hit::End { END } else if down { DOWN } else { HOVER }); }
                text(dc, f.icon, icon, r.left + p(12), r, TEXT);
                if wide { text(dc, f.text, label, r.left + p(33), r, TEXT); }
                hits[hit as usize] = r;
                right = r.left - p(4);
            }

            // Kiri: titik status, nama, jalur. Dipotong sebelum menabrak tombol.
            let line = RECT { left: 0, top: 0, right: right - p(8), bottom: h };
            let (r, y) = (p(4), h / 2);
            round(dc, RECT { left: p(16), top: y - r, right: p(16) + 2 * r, bottom: y + r }, 2 * r, if i.tone == Tone::Good { GOOD } else { WARN });
            let mut x = p(34);
            // Di mode jendela namanya sudah ada di judul.
            if self.is_full() {
                text(dc, f.bold, &i.name, x, line, TEXT);
                x += width(dc, f.bold, &i.name) + p(14);
            }
            // Kabar transfer lebih penting daripada jalurnya, bila tidak muat keduanya.
            let moving = i.moving.as_ref().map(|m| {
                let act = m.act.map_or(0, |a| p(8) + if a == Act::Stop { p(30) } else { width(dc, f.text, SHOW) + p(20) });
                (m, width(dc, f.text, &m.text), act)
            });
            let status = width(dc, f.text, &i.status) + p(14);
            if moving.is_none_or(|(_, tw, act)| x + status + tw + act <= line.right) {
                text(dc, f.text, &i.status, x, line, if i.tone == Tone::Good { DIM } else { WARN });
                x += status;
            }
            if let Some((m, tw, act)) = moving {
                let end = (x + tw).min(line.right - act);
                text(dc, f.text, &m.text, x, RECT { right: end, ..line }, if m.tone == Tone::Good { TEXT } else { WARN });
                if let Some(a) = m.act {
                    let r = RECT { left: end + p(8), top: p(7), right: end + act, bottom: h - p(7) };
                    if self.hover.get() == Some(Hit::Act) { round(dc, r, p(6), if self.pressed.get() == Some(Hit::Act) { DOWN } else { HOVER }); }
                    if a == Act::Stop { text(dc, f.icon, "\u{E711}", r.left + p(9), r, DIM); } else { text(dc, f.text, SHOW, r.left + p(10), r, GOOD); }
                    hits[Hit::Act as usize] = r;
                }
                if let Some(part) = m.part { fill(dc, RECT { left: 0, top: h - p(2), right: (w as f32 * part) as i32, bottom: h }, GOOD); }
            } else if i.view_only && x < line.right { text(dc, f.text, "Hanya melihat", x, line, DIM); }
            self.hits.set(hits);
        }
    }
}

/// Tombol di samping kiriman yang sudah selesai.
const SHOW: &str = "Tunjukkan";

unsafe fn dropped(drop: HDROP) -> Vec<PathBuf> {
    unsafe {
        let all = (0..DragQueryFileW(drop, u32::MAX, None)).map(|i| {
            let mut b = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
            let n = DragQueryFileW(drop, i, Some(&mut b)) as usize;
            PathBuf::from(HSTRING::from_wide(&b[..n]).to_os_string())
        }).collect();
        DragFinish(drop);
        all
    }
}

/// Menjawab `WM_PAINT` untuk bagian atas jendela setinggi `h`. Digambar di
/// memori dulu supaya tidak berkedip.
pub(crate) unsafe fn paint(hwnd: HWND, h: i32, draw: impl FnOnce(HDC, i32)) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut c = RECT::default();
        let _ = GetClientRect(hwnd, &mut c);
        let w = c.right;
        if w > 0 && h > 0 {
            let mem = CreateCompatibleDC(Some(dc));
            let bmp = CreateCompatibleBitmap(dc, w, h);
            let old = SelectObject(mem, bmp.into());
            SetBkMode(mem, TRANSPARENT);
            draw(mem, w);
            let _ = BitBlt(dc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

pub(crate) unsafe fn fill(dc: HDC, r: RECT, c: COLORREF) { unsafe { let b = CreateSolidBrush(c); FillRect(dc, &r, b); let _ = DeleteObject(b.into()); } }

pub(crate) unsafe fn round(dc: HDC, r: RECT, radius: i32, c: COLORREF) {
    unsafe {
        let (b, pen) = (CreateSolidBrush(c), CreatePen(PS_SOLID, 1, c));
        let old = (SelectObject(dc, b.into()), SelectObject(dc, pen.into()));
        let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, radius, radius);
        SelectObject(dc, old.0);
        SelectObject(dc, old.1);
        let _ = (DeleteObject(b.into()), DeleteObject(pen.into()));
    }
}

pub(crate) unsafe fn width(dc: HDC, f: HFONT, s: &str) -> i32 {
    let (mut size, t) = (SIZE::default(), s.encode_utf16().collect::<Vec<_>>());
    unsafe { SelectObject(dc, f.into()); let _ = GetTextExtentPoint32W(dc, &t, &mut size); }
    size.cx
}

pub(crate) unsafe fn text(dc: HDC, f: HFONT, s: &str, x: i32, line: RECT, c: COLORREF) {
    let mut t: Vec<u16> = s.encode_utf16().collect();
    let mut r = RECT { left: x, ..line };
    if t.is_empty() || r.left >= r.right { return; }
    unsafe {
        SelectObject(dc, f.into());
        SetTextColor(dc, c);
        DrawTextW(dc, &mut t, &mut r, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
    }
}

unsafe extern "system" fn frame_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Frame;
        let Some(f) = ptr.as_ref() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        let (x, y) = ((lp.0 & 0xffff) as i16 as i32, (lp.0 >> 16 & 0xffff) as i16 as i32);
        match msg {
            WM_PAINT => { let h = f.height(); paint(hwnd, h, |dc, w| f.draw(dc, w, h)); }
            WM_ERASEBKGND => return LRESULT(1),
            WM_SIZE => f.layout(hwnd),
            WM_SETFOCUS => { let _ = SetFocus(Some(f.video)); }
            WM_ACTIVATE => { (f.click)(Click::Front(wp.0 & 0xffff != 0)); return DefWindowProcW(hwnd, msg, wp, lp); }
            REFRESH => {
                // Kursor "dilarang" muncul sendiri bila PC tujuan tidak menerima file.
                let (on, busy) = { let i = f.bar.0.lock().unwrap(); (i.files, i.moving.as_ref().is_some_and(|m| m.act == Some(Act::Stop))) };
                for w in [hwnd, f.video] { DragAcceptFiles(w, on); }
                f.redraw(hwnd);
                // Hasilnya juga harus terlihat di layar penuh.
                if f.busy.replace(busy) && !busy { f.peek(hwnd, 4000); }
            }
            WM_DROPFILES => {
                (f.click)(Click::Wish(Wish::Send(dropped(HDROP(wp.0 as *mut _)))));
                f.peek(hwnd, 4000);
            }
            WM_MOUSEMOVE => {
                let h = f.hit(x, y);
                if f.hover.replace(h) != h { f.redraw(hwnd); }
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            WM_MOUSELEAVE => { f.hover.set(None); f.pressed.set(None); f.redraw(hwnd); }
            WM_LBUTTONDOWN => { f.pressed.set(f.hit(x, y)); f.redraw(hwnd); }
            WM_LBUTTONUP => {
                let hit = f.pressed.take().filter(|p| f.hit(x, y) == Some(*p));
                f.redraw(hwnd);
                match hit {
                    Some(Hit::Full) => f.toggle_full(hwnd),
                    Some(Hit::End) => { let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); }
                    Some(Hit::File) => { f.hover.set(None); f.file_menu(hwnd); f.redraw(hwnd); }
                    Some(Hit::Act) => {
                        let act = f.bar.0.lock().unwrap().moving.as_ref().and_then(|m| m.act);
                        if let Some(a) = act { (f.click)(Click::Act(a)); }
                        let _ = SetFocus(Some(f.video));
                    }
                    None => { let _ = SetFocus(Some(f.video)); }
                }
            }
            WM_LBUTTONDBLCLK => {}
            EDGE => if !f.shown.get() && lp.0 <= 0 {
                f.shown.set(true);
                f.layout(hwnd);
                SetTimer(Some(hwnd), HIDE_TIMER, 900, None);
            },
            WM_TIMER => f.maybe_hide(hwnd),
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xffff) as u32;
                f.dpi.set(dpi);
                f.fonts.replace(Fonts::new(dpi)).free();
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            WM_GETMINMAXINFO => {
                let m = &mut *(lp.0 as *mut MINMAXINFO);
                m.ptMinTrackSize = POINT { x: px(420, f.dpi.get()), y: px(300, f.dpi.get()) };
            }
            // Setelah bertanya, `f` mungkin sudah dilepas bersama jendelanya.
            WM_CLOSE => if !f.busy.get() || MessageBoxW(Some(hwnd), w!("Transfer file belum selesai dan akan dibatalkan."), w!("Putuskan sesi?"), MB_OKCANCEL | MB_ICONWARNING) == IDOK { let _ = DestroyWindow(hwnd); },
            ENDED => { let _ = DestroyWindow(hwnd); }
            WM_DESTROY => PostQuitMessage(0),
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                f.fonts.get().free();
                drop(Box::from_raw(ptr));
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

// ---------------------------------------------------------------- video

struct Video { size: VideoSize, buttons: Cell<u8>, full: Arc<AtomicU64>, send: Box<dyn Fn(Input)> }

unsafe extern "system" fn video_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Video;
        let Some(s) = ptr.as_ref() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        let (lo, hi) = ((lp.0 & 0xffff) as i16, (lp.0 >> 16 & 0xffff) as i16);
        let wheel = (wp.0 >> 16 & 0xffff) as i16;
        match msg {
            WM_MOUSEMOVE => {
                if s.full.load(Relaxed) == 1 && hi <= 0 { if let Ok(p) = GetParent(hwnd) { let _ = PostMessageW(Some(p), EDGE, WPARAM(0), LPARAM(hi as isize)); } }
                move_to(hwnd, s, lo as i32, hi as i32);
            }
            WM_LBUTTONDOWN => { let _ = SetFocus(Some(hwnd)); button(hwnd, s, Button::Left, 1, true); }
            WM_LBUTTONUP => button(hwnd, s, Button::Left, 1, false),
            WM_RBUTTONDOWN => button(hwnd, s, Button::Right, 2, true),
            WM_RBUTTONUP => button(hwnd, s, Button::Right, 2, false),
            WM_MBUTTONDOWN => button(hwnd, s, Button::Middle, 4, true),
            WM_MBUTTONUP => button(hwnd, s, Button::Middle, 4, false),
            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                let (b, bit) = if wheel == 1 { (Button::X1, 8) } else { (Button::X2, 16) };
                button(hwnd, s, b, bit, msg == WM_XBUTTONDOWN);
                return LRESULT(1);
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                // Khusus roda, koordinatnya relatif layar.
                let mut p = POINT { x: lo as i32, y: hi as i32 };
                let _ = ScreenToClient(hwnd, &mut p);
                move_to(hwnd, s, p.x, p.y);
                (s.send)(if msg == WM_MOUSEWHEEL { Input::Wheel { dx: 0, dy: wheel } } else { Input::Wheel { dx: wheel, dy: 0 } });
            }
            // SYSKEY mencakup kombinasi Alt; Alt+F4 pun diteruskan ke host.
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                let (scancode, extended) = ((lp.0 >> 16 & 0xff) as u16, lp.0 >> 24 & 1 == 1);
                if scancode != 0 { (s.send)(Input::Key { scancode, extended, down: msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN }); }
            }
            WM_DROPFILES => if let Ok(p) = GetParent(hwnd) { SendMessageW(p, msg, Some(wp), Some(lp)); },
            WM_KILLFOCUS => { s.buttons.set(0); (s.send)(Input::ReleaseAll); }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

unsafe fn button(hwnd: HWND, s: &Video, b: Button, bit: u8, down: bool) {
    // Capture membuat drag tetap terbaca saat kursor keluar jendela.
    let now = if down { s.buttons.get() | bit } else { s.buttons.get() & !bit };
    s.buttons.set(now);
    unsafe { if down { SetCapture(hwnd); } else if now == 0 { let _ = ReleaseCapture(); } }
    (s.send)(Input::MouseButton { button: b, down });
}

unsafe fn move_to(hwnd: HWND, s: &Video, x: i32, y: i32) {
    let mut c = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut c) }.is_err() { return; }
    if let Some((x, y)) = to_host(s.size.get(), (c.right as u32, c.bottom as u32), x, y) { (s.send)(Input::MouseMove { x, y }); }
}
