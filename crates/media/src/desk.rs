//! FalDesk di luar jendelanya: ikon di area notifikasi, kartu izin di pojok
//! kanan bawah, dan tombol kecil di tepi kanan layar selama ada yang tersambung.
//!
//! Semuanya hidup di satu thread. Keadaannya dibaca ulang lewat `scene` setiap
//! kali dikabari, jadi tidak ada kabar yang bisa terlewat. Seperti di
//! `window.rs`, prosedur jendela bisa dipanggil ulang di tengah panggilannya
//! sendiri, jadi statusnya memakai `Cell`, dan `RefCell` hanya dipinjam sebentar.
use crate::window::{BACK, DIM, DOWN, END, Fonts, GOOD, HOVER, TEXT, WM_MOUSELEAVE, fill, paint, px, rgb, round, run, text, width};
use crate::dpi::GetDpiForWindow;
use anyhow::{Context, Result};
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

/// Yang harus terlihat sekarang.
pub struct Scene { pub tip: String, pub accepting: bool, pub ask: Option<Ask>, pub guests: Vec<Guest> }

/// Permintaan izin; `no` ikut dikembalikan bersama jawabannya.
#[derive(Clone, PartialEq)]
pub struct Ask { pub no: u64, pub name: String, pub what: String, pub left: Duration }

/// Yang sedang tersambung; `no` membedakannya dari tamu lain.
#[derive(Clone, PartialEq)]
pub struct Guest { pub no: u64, pub name: String, pub detail: String, pub note: String }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click { Open, Quit, /** Berhenti tanpa bertanya, walau ada sesi. */ Leave, Accepting(bool), Answer { no: u64, yes: bool, always: bool }, /** Nomor tamunya. */ Kick(u64) }

const CLASS: PCWSTR = w!("faldesk-tray");
const REFRESH: u32 = WM_APP + 1;
const TRAY: u32 = WM_APP + 2;
const SAY: u32 = WM_APP + 3;
/// Dari proses FalDesk lain, lihat [`tell_other`]. Angkanya tidak boleh berubah
/// antar versi.
pub(crate) const OPEN: u32 = WM_APP + 10;
pub(crate) const QUIT: u32 = WM_APP + 11;
pub(crate) const LEAVE: u32 = WM_APP + 12;

/// Enter atau spasi di ikon baki.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const TICK: usize = 1;
/// Kartu yang baru muncul di bawah kursor tidak boleh langsung terjawab oleh
/// klik yang ditujukan ke yang lain.
const TOO_SOON: Duration = Duration::from_millis(700);
/// Nama tamu terlihat selama ini sebelum mengecil menjadi tombol.
const GREET: Duration = Duration::from_secs(6);

/// `false` bila tidak ada FalDesk lain yang punya ikon baki.
pub(crate) fn tell_other(title: &str, what: u32) -> bool {
    other(title).is_ok_and(|w| unsafe { PostMessageW(Some(w), what, WPARAM(0), LPARAM(0)) }.is_ok())
}

pub(crate) fn other(title: &str) -> windows::core::Result<HWND> { unsafe { FindWindowW(CLASS, &HSTRING::from(title)) } }

/// Pegangan dari thread lain.
#[derive(Clone)]
pub struct Desk { owner: isize, words: Arc<Mutex<Option<(String, String)>>> }

impl Desk {
    /// `scene` dan `on` dipanggil di thread milik `Desk`, dan tidak boleh menunggu lama.
    pub fn start(title: &str, scene: impl Fn() -> Scene + Send + 'static, on: impl Fn(Click) + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (title, words) = (HSTRING::from(title), Arc::<Mutex<Option<(String, String)>>>::default());
        let w = words.clone();
        std::thread::Builder::new().name("baki".into()).spawn(move || {
            let made = unsafe { create(&title, Box::new(scene), Box::new(on), w) };
            let ok = made.is_ok();
            let _ = tx.send(made);
            if ok { run(); }
        })?;
        Ok(Self { owner: rx.recv().context("thread baki berhenti")??, words })
    }

    pub fn refresh(&self) { self.post(REFRESH); }

    /// Pemberitahuan Windows dari ikon baki.
    pub fn say(&self, title: &str, text: &str) {
        *self.words.lock().unwrap() = Some((title.into(), text.into()));
        self.post(SAY);
    }

    /// Menghapus ikonnya. Tanpa ini ia tertinggal sampai tersentuh kursor.
    pub fn stop(&self) { unsafe { SendMessageTimeoutW(self.hwnd(), WM_CLOSE, WPARAM(0), LPARAM(0), SMTO_NORMAL, 2000, None); } }

    fn hwnd(&self) -> HWND { HWND(self.owner as *mut _) }
    fn post(&self, m: u32) { unsafe { let _ = PostMessageW(Some(self.hwnd()), m, WPARAM(0), LPARAM(0)); } }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Act { Yes, No, Always, Kick(u64), Fold }

#[derive(Clone, Copy)]
enum Kind { Solid, Quiet, Danger }

enum Draw { Line(HFONT, COLORREF, String), Para(COLORREF, String), Button(Kind, &'static str), Check(bool, &'static str), Dot, /** Isinya digambar di bawah sekian piksel. */ Icon(&'static str, i32) }

struct Item { at: RECT, act: Option<Act>, draw: Draw }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role { Ask, Guest }

/// Jendela kecil yang selalu di atas dan tidak pernah mengambil fokus.
struct Popup {
    role: Role,
    hwnd: HWND,
    dpi: Cell<u32>,
    fonts: Cell<Fonts>,
    items: RefCell<Vec<Item>>,
    hover: Cell<Option<Act>>,
    pressed: Cell<Option<Act>>,
    /// Kursor dan tepi atas jendela saat tombol mouse ditekan.
    grab: Cell<Option<(i32, i32)>>,
    dragged: Cell<bool>,
}

struct State {
    owner: HWND,
    icon: HICON,
    /// Dikirim Explorer setiap kali bilah tugasnya dibuat ulang.
    reborn: u32,
    scene: Box<dyn Fn() -> Scene>,
    on: Box<dyn Fn(Click)>,
    words: Arc<Mutex<Option<(String, String)>>>,
    tip: RefCell<String>,
    accepting: Cell<bool>,
    ask: RefCell<Option<Ask>>,
    guests: RefCell<Vec<Guest>>,
    /// Kapan kartu izin yang sekarang muncul.
    asked: Cell<Instant>,
    always: Cell<bool>,
    folded: Cell<bool>,
    /// Kartu tamu yang terbuka sendiri mengecil pada saat ini. `None` bila
    /// pengguna yang membukanya: selanjutnya terserah ia.
    greet: Cell<Option<Instant>>,
    /// Letak tombol di tepi kanan, 0 paling atas dan 1 paling bawah.
    height: Cell<f32>,
    popups: [Popup; 2],
}

unsafe fn create(title: &HSTRING, scene: Box<dyn Fn() -> Scene>, on: Box<dyn Fn(Click)>, words: Arc<Mutex<Option<(String, String)>>>) -> Result<isize> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let arrow = LoadCursorW(None, IDC_ARROW)?;
        let class = WNDCLASSW { lpfnWndProc: Some(owner_proc), hInstance: instance, lpszClassName: CLASS, ..Default::default() };
        let popup = WNDCLASSW { style: CS_DROPSHADOW, lpfnWndProc: Some(popup_proc), hInstance: instance, lpszClassName: w!("faldesk-popup"), hCursor: arrow, ..Default::default() };
        RegisterClassW(&class);
        RegisterClassW(&popup);
        // Jendela biasa yang tidak pernah tampil: jendela khusus pesan tidak
        // menerima kabar bilah tugas dan tidak bisa dicari proses lain.
        let owner = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, title, WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)?;
        let make = |role| -> Result<Popup> {
            let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, popup.lpszClassName, title, WS_POPUP, 0, 0, 1, 1, Some(owner), None, Some(instance), None)?;
            // Hanya dikenal Windows 11; di Windows 10 sudutnya tetap siku.
            let (corner, edge) = (DWMWCP_ROUND, rgb(52, 57, 68).0);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corner).cast(), 4);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&raw const edge).cast(), 4);
            let dpi = GetDpiForWindow(hwnd);
            Ok(Popup { role, hwnd, dpi: Cell::new(dpi), fonts: Cell::new(Fonts::new(dpi)), items: RefCell::default(), hover: Cell::new(None), pressed: Cell::new(None), grab: Cell::new(None), dragged: Cell::new(false) })
        };
        let small = |m| GetSystemMetrics(m);
        let icon = LoadImageW(Some(instance), PCWSTR(1 as *const u16), IMAGE_ICON, small(SM_CXSMICON), small(SM_CYSMICON), LR_DEFAULTCOLOR).map(|h| HICON(h.0)).or_else(|_| LoadIconW(None, IDI_APPLICATION))?;
        let now = Instant::now();
        let s = Box::new(State {
            owner, icon, reborn: RegisterWindowMessageW(w!("TaskbarCreated")), scene, on, words, tip: RefCell::default(), accepting: Cell::new(true),
            ask: RefCell::default(), guests: RefCell::default(), asked: Cell::new(now), always: Cell::new(false), folded: Cell::new(true), greet: Cell::new(None),
            height: Cell::new(0.5), popups: [make(Role::Ask)?, make(Role::Guest)?],
        });
        let hwnds = [owner, s.popups[0].hwnd, s.popups[1].hwnd];
        let p = Box::into_raw(s);
        for h in hwnds { SetWindowLongPtrW(h, GWLP_USERDATA, p as isize); }
        (*p).add_icon();
        (*p).sync();
        Ok(owner.0 as isize)
    }
}

/// Menyalin sebanyak yang muat, selalu diakhiri nol.
fn put(to: &mut [u16], s: &str) {
    to.fill(0);
    let room = to.len() - 1;
    for (t, c) in to[..room].iter_mut().zip(s.encode_utf16()) { *t = c; }
}

fn inside(r: &RECT, x: i32, y: i32) -> bool { (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y) }

impl State {
    fn popup(&self, role: Role) -> &Popup { &self.popups[role as usize] }

    // ------------------------------------------------------------ baki

    fn data(&self, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.owner, uID: 1, uFlags: flags, uCallbackMessage: TRAY, hIcon: self.icon, ..Default::default() };
        put(&mut d.szTip, &self.tip.borrow());
        d
    }

    unsafe fn add_icon(&self) {
        let mut d = self.data(NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() { tracing::warn!("ikon baki belum bisa dipasang"); }
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }

    unsafe fn speak(&self) {
        let Some((title, body)) = self.words.lock().unwrap().take() else { return };
        let mut d = self.data(NIF_INFO);
        put(&mut d.szInfoTitle, &title);
        put(&mut d.szInfo, &body);
        d.dwInfoFlags = NIIF_NONE;
        unsafe { let _ = Shell_NotifyIconW(NIM_MODIFY, &d); }
    }

    unsafe fn menu(&self, x: i32, y: i32) {
        const CMD_OPEN: usize = 1;
        const CMD_ACCEPT: usize = 2;
        const CMD_QUIT: usize = 3;
        /// Ditambah urutan tamunya.
        const CMD_KICK: usize = 100;
        unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let add = |id, on: bool, s: &str| { let _ = AppendMenuW(m, if on { MF_STRING | MF_CHECKED } else { MF_STRING }, id, &HSTRING::from(s)); };
            let line = || { let _ = AppendMenuW(m, MF_SEPARATOR, 0, None); };
            add(CMD_OPEN, false, "Buka FalDesk");
            let _ = SetMenuDefaultItem(m, CMD_OPEN as u32, 0);
            line();
            add(CMD_ACCEPT, self.accepting.get(), "Terima koneksi");
            // `&` di menu berarti garis bawah.
            // Disalin: daftarnya bisa berubah selagi menunya terbuka.
            let guests = self.guests.borrow().clone();
            for (n, g) in guests.iter().enumerate() { add(CMD_KICK + n, false, &format!("Putuskan {}", g.name.replace('&', "&&"))); }
            line();
            add(CMD_QUIT, false, "Keluar");
            // Tanpa ini menunya tidak tertutup saat mengeklik di tempat lain.
            let _ = SetForegroundWindow(self.owner);
            let picked = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, x, y, None, self.owner, None).0 as usize;
            let _ = PostMessageW(Some(self.owner), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(m);
            match picked {
                CMD_OPEN => (self.on)(Click::Open),
                CMD_ACCEPT => (self.on)(Click::Accepting(!self.accepting.get())),
                CMD_QUIT => (self.on)(Click::Quit),
                n => if let Some(g) = n.checked_sub(CMD_KICK).and_then(|n| guests.get(n)) { (self.on)(Click::Kick(g.no)); },
            }
        }
    }

    // ------------------------------------------------------------ kartu dan tombol

    /// Menyamakan yang terlihat dengan keadaan sekarang.
    unsafe fn sync(&self) {
        let (s, now) = ((self.scene)(), Instant::now());
        self.accepting.set(s.accepting);
        unsafe {
            if *self.tip.borrow() != s.tip {
                *self.tip.borrow_mut() = s.tip;
                let _ = Shell_NotifyIconW(NIM_MODIFY, &self.data(NIF_TIP | NIF_SHOWTIP));
            }
            let fresh = s.ask.as_ref().is_some_and(|a| self.ask.borrow().as_ref().is_none_or(|o| o.no != a.no));
            if fresh { self.asked.set(now); self.always.set(false); let _ = MessageBeep(MB_ICONASTERISK); }
            let arrived = s.guests.iter().any(|g| self.guests.borrow().iter().all(|o| o.no != g.no));
            if arrived { self.folded.set(false); self.greet.set(Some(now + GREET)); }
            let (ask, guest) = (s.ask.is_some(), !s.guests.is_empty());
            *self.ask.borrow_mut() = s.ask;
            *self.guests.borrow_mut() = s.guests;
            if self.greet.get().is_some_and(|t| now >= t) && self.popup(Role::Guest).hover.get().is_none() { self.greet.set(None); self.folded.set(true); }
            for (role, on) in [(Role::Ask, ask), (Role::Guest, guest)] { self.show(role, on); }
            // Hitungan mundur dan lama tersambung berubah tiap detik.
            if ask || guest { SetTimer(Some(self.owner), TICK, 1000, None); } else { let _ = KillTimer(Some(self.owner), TICK); }
        }
    }

    unsafe fn show(&self, role: Role, on: bool) {
        let p = self.popup(role);
        unsafe {
            if !on { let _ = ShowWindow(p.hwnd, SW_HIDE); p.hover.set(None); p.pressed.set(None); p.grab.set(None); return; }
            let dpi = GetDpiForWindow(p.hwnd);
            if p.dpi.replace(dpi) != dpi { p.fonts.replace(Fonts::new(dpi)).free(); }
            let ((w, h), items) = self.build(role, |v| px(v, dpi), p.fonts.get());
            *p.items.borrow_mut() = items;
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut m);
            let a = m.rcWork;
            let (x, y) = match role {
                Role::Ask => (a.right - w - px(16, dpi), a.bottom - h - px(16, dpi)),
                Role::Guest => (a.right - w - px(4, dpi), (a.top + ((a.bottom - a.top) as f32 * self.height.get()) as i32 - h / 2).clamp(a.top, (a.bottom - h).max(a.top))),
            };
            let _ = SetWindowPos(p.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(p.hwnd), None, false);
        }
    }

    fn build(&self, role: Role, p: impl Fn(i32) -> i32, f: Fonts) -> ((i32, i32), Vec<Item>) {
        let rect = |x, y, w, h| RECT { left: p(x), top: p(y), right: p(x + w), bottom: p(y + h) };
        let still = |at, draw| Item { at, act: None, draw };
        let live = |at, act, draw| Item { at, act: Some(act), draw };
        let mut v = vec![];
        let (w, h) = match role {
            Role::Ask => {
                let a = self.ask.borrow();
                let Some(a) = a.as_ref() else { return ((1, 1), v) };
                v.push(still(rect(20, 14, 220, 24), Draw::Line(f.text, DIM, "Permintaan izin".into())));
                v.push(still(rect(268, 14, 60, 24), Draw::Line(f.text, DIM, format!("{} detik", a.left.as_secs()))));
                v.push(still(rect(20, 38, 304, 30), Draw::Line(f.big, TEXT, a.name.clone())));
                v.push(still(rect(20, 72, 304, 40), Draw::Para(DIM, a.what.clone())));
                v.push(live(rect(16, 118, 312, 32), Act::Always, Draw::Check(self.always.get(), "Selalu izinkan PC ini, tanpa bertanya lagi")));
                v.push(live(rect(20, 160, 148, 38), Act::No, Draw::Button(Kind::Quiet, "Tolak")));
                v.push(live(rect(176, 160, 148, 38), Act::Yes, Draw::Button(Kind::Solid, "Izinkan")));
                (344, 218)
            }
            Role::Guest if self.folded.get() => {
                v.push(live(rect(0, 0, 28, 64), Act::Fold, Draw::Icon("\u{E76B}", 18)));
                v.push(still(rect(10, 12, 8, 8), Draw::Dot));
                (28, 64)
            }
            Role::Guest => {
                let all = self.guests.borrow();
                let g = match &all[..] {
                    [] => return ((1, 1), v),
                    [g] => g,
                    all => {
                        let h = 52 + 48 * all.len() as i32;
                        v.push(live(rect(0, 0, 28, h), Act::Fold, Draw::Icon("\u{E76C}", 0)));
                        v.push(still(rect(40, 22, 8, 8), Draw::Dot));
                        v.push(still(rect(56, 14, 208, 24), Draw::Line(f.text, GOOD, format!("{} orang tersambung", all.len()))));
                        for (n, g) in all.iter().enumerate() {
                            let y = 44 + 48 * n as i32;
                            v.push(still(rect(40, y, 184, 22), Draw::Line(f.bold, TEXT, g.name.clone())));
                            v.push(still(rect(40, y + 20, 184, 20), Draw::Line(f.text, DIM, g.detail.clone())));
                            v.push(live(rect(232, y + 4, 34, 34), Act::Kick(g.no), Draw::Icon("\u{E711}", 0)));
                        }
                        return ((p(280), p(h)), v);
                    }
                };
                let more = if g.note.is_empty() { 0 } else { 20 };
                let h = 138 + more;
                v.push(live(rect(0, 0, 28, h), Act::Fold, Draw::Icon("\u{E76C}", 0)));
                v.push(still(rect(40, 22, 8, 8), Draw::Dot));
                v.push(still(rect(56, 14, 208, 24), Draw::Line(f.text, GOOD, "Sedang tersambung".into())));
                v.push(still(rect(40, 36, 224, 22), Draw::Line(f.bold, TEXT, g.name.clone())));
                v.push(still(rect(40, 58, 224, 20), Draw::Line(f.text, DIM, g.detail.clone())));
                if more > 0 { v.push(still(rect(40, 78, 224, 20), Draw::Line(f.text, DIM, g.note.clone()))); }
                v.push(live(rect(40, 88 + more, 224, 36), Act::Kick(g.no), Draw::Button(Kind::Danger, "Putuskan")));
                (280, h)
            }
        };
        ((p(w), p(h)), v)
    }

    unsafe fn paint(&self, p: &Popup) {
        unsafe {
            let mut c = RECT::default();
            let _ = GetClientRect(p.hwnd, &mut c);
            paint(p.hwnd, c.bottom, |dc, _| {
                fill(dc, c, BACK);
                for i in p.items.borrow().iter() {
                    let (hot, down) = (i.act.is_some() && p.hover.get() == i.act, i.act.is_some() && p.pressed.get() == i.act);
                    item(dc, i, p.fonts.get(), p.dpi.get(), hot, down);
                }
            });
        }
    }

    unsafe fn click(&self, act: Act) {
        let ask = self.ask.borrow().as_ref().map(|a| a.no);
        match act {
            Act::Always => self.always.set(!self.always.get()),
            Act::Fold => { self.folded.set(!self.folded.get()); self.greet.set(None); }
            Act::Kick(no) => (self.on)(Click::Kick(no)),
            Act::Yes | Act::No if self.asked.get().elapsed() < TOO_SOON => {}
            Act::Yes | Act::No => if let Some(no) = ask { (self.on)(Click::Answer { no, yes: act == Act::Yes, always: self.always.get() }); }
        }
        unsafe { self.sync(); }
    }

    /// Tombol di tepi layar bisa digeser naik turun, supaya tidak menutupi apa pun.
    unsafe fn drag(&self, p: &Popup) {
        let Some((from, top)) = p.grab.get().filter(|_| p.role == Role::Guest) else { return };
        unsafe {
            let mut c = POINT::default();
            let _ = GetCursorPos(&mut c);
            if !p.dragged.get() && (c.y - from).abs() < px(5, p.dpi.get()) { return; }
            p.dragged.set(true);
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut m);
            let (a, mut r) = (m.rcWork, RECT::default());
            let _ = GetWindowRect(p.hwnd, &mut r);
            let h = r.bottom - r.top;
            let y = (top + c.y - from).clamp(a.top, (a.bottom - h).max(a.top));
            self.height.set((y + h / 2 - a.top) as f32 / (a.bottom - a.top).max(1) as f32);
            let _ = SetWindowPos(p.hwnd, None, r.left, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

unsafe fn item(dc: HDC, i: &Item, f: Fonts, dpi: u32, hot: bool, down: bool) {
    let (p, r) = (|v| px(v, dpi), i.at);
    unsafe {
        match &i.draw {
            Draw::Line(font, c, s) => text(dc, *font, s, r.left, r, *c),
            Draw::Para(c, s) => {
                let (mut t, mut r): (Vec<u16>, _) = (s.encode_utf16().collect(), r);
                SelectObject(dc, f.text.into());
                SetTextColor(dc, *c);
                DrawTextW(dc, &mut t, &mut r, DT_WORDBREAK | DT_NOPREFIX | DT_END_ELLIPSIS);
            }
            Draw::Button(kind, s) => {
                let (back, ink) = match kind {
                    Kind::Solid => (if down { DIM } else if hot { rgb(214, 217, 222) } else { TEXT }, BACK),
                    Kind::Quiet => (if down { rgb(66, 72, 85) } else if hot { DOWN } else { HOVER }, TEXT),
                    Kind::Danger => (if down { rgb(150, 36, 34) } else if hot { rgb(214, 62, 58) } else { END }, TEXT),
                };
                round(dc, r, p(8), back);
                text(dc, f.bold, s, r.left + (r.right - r.left - width(dc, f.bold, s)) / 2, r, ink);
            }
            Draw::Check(on, s) => {
                if hot { round(dc, r, p(8), HOVER); }
                let (y, x) = ((r.top + r.bottom) / 2, r.left + p(4));
                let b = RECT { left: x, top: y - p(9), right: x + p(18), bottom: y + p(9) };
                round(dc, b, p(5), if *on { GOOD } else { DIM });
                if *on { text(dc, f.icon, "\u{E73E}", b.left + (p(18) - width(dc, f.icon, "\u{E73E}")) / 2, b, BACK); } else {
                    round(dc, RECT { left: b.left + p(1), top: b.top + p(1), right: b.right - p(1), bottom: b.bottom - p(1) }, p(4), if hot { HOVER } else { BACK });
                }
                text(dc, f.text, s, b.right + p(10), r, TEXT);
            }
            Draw::Dot => round(dc, r, r.right - r.left, GOOD),
            Draw::Icon(s, below) => {
                if hot { fill(dc, r, HOVER); }
                text(dc, f.icon, s, r.left + (r.right - r.left - width(dc, f.icon, s)) / 2, RECT { top: r.top + p(*below), ..r }, if hot { TEXT } else { DIM });
            }
        }
    }
}

unsafe extern "system" fn owner_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        let Some(s) = ptr.as_ref() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        match msg {
            REFRESH | WM_DISPLAYCHANGE => s.sync(),
            WM_TIMER => s.sync(),
            // Area kerja berubah, misalnya bilah tugas dipindah.
            WM_SETTINGCHANGE => s.sync(),
            SAY => s.speak(),
            OPEN => (s.on)(Click::Open),
            QUIT => (s.on)(Click::Quit),
            LEAVE => (s.on)(Click::Leave),
            TRAY => match (lp.0 & 0xffff) as u32 {
                NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => (s.on)(Click::Open),
                WM_CONTEXTMENU => s.menu((wp.0 & 0xffff) as i16 as i32, (wp.0 >> 16 & 0xffff) as i16 as i32),
                _ => {}
            },
            WM_CLOSE => { let _ = DestroyWindow(hwnd); }
            WM_DESTROY => {
                let _ = Shell_NotifyIconW(NIM_DELETE, &s.data(NIF_MESSAGE));
                PostQuitMessage(0);
            }
            // `State` sengaja tidak dilepas: menu yang sedang terbuka masih
            // memakainya, dan ini hanya terjadi saat FalDesk berhenti.
            WM_NCDESTROY => { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0); }
            m if m == s.reborn => s.add_icon(),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        let Some(s) = ptr.as_ref() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        let Some(p) = s.popups.iter().find(|p| p.hwnd == hwnd) else { return DefWindowProcW(hwnd, msg, wp, lp) };
        let (x, y) = ((lp.0 & 0xffff) as i16 as i32, (lp.0 >> 16 & 0xffff) as i16 as i32);
        let hit = || p.items.borrow().iter().find(|i| i.act.is_some() && inside(&i.at, x, y)).and_then(|i| i.act);
        let redraw = || { let _ = InvalidateRect(Some(hwnd), None, false); };
        match msg {
            WM_PAINT => s.paint(p),
            WM_ERASEBKGND => return LRESULT(1),
            // Yang sedang dikerjakan orang di PC ini tidak boleh kehilangan fokus.
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_MOUSEMOVE => {
                s.drag(p);
                let h = hit();
                if p.hover.replace(h) != h { redraw(); }
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            WM_MOUSELEAVE => { p.hover.set(None); redraw(); }
            WM_LBUTTONDOWN => {
                let (mut c, mut r) = (POINT::default(), RECT::default());
                let _ = GetCursorPos(&mut c);
                let _ = GetWindowRect(hwnd, &mut r);
                p.grab.set(Some((c.y, r.top)));
                p.dragged.set(false);
                p.pressed.set(hit());
                SetCapture(hwnd);
                redraw();
            }
            WM_LBUTTONUP => {
                let act = p.pressed.take().filter(|a| hit() == Some(*a) && !p.dragged.get());
                p.grab.set(None);
                let _ = ReleaseCapture();
                redraw();
                if let Some(a) = act { s.click(a); }
            }
            WM_CAPTURECHANGED => { p.grab.set(None); p.pressed.set(None); redraw(); }
            WM_DPICHANGED => s.sync(),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}
