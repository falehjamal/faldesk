//! Jendela sesi dengan X11 langsung, juga di Wayland lewat XWayland: ringan, dan memberi
//! kode tombol fisik. Bingkai berisi bilah kontrol di atas, dan jendela anak untuk video.
use crate::bar::{RUSH, to_host};
pub use crate::bar::{Act, Bar, Click, LANES, Lane, Moving, Tone, VideoSize, Wish, offers};
use crate::draw::{Canvas, Rect, Rgb, Type};
use crate::keys::from_linux;
use crate::x11::{check_format, connect, wait};
use anyhow::{Context, Result};
use rf_proto::msg::{Button, Input};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection as _};
use x11rb::properties::WmSizeHints;
use x11rb::protocol::Event;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

// ---------------------------------------------------------------- satu aplikasi

type OnOpen = Box<dyn Fn() + Send>;
static ON_OPEN: Mutex<Option<OnOpen>> = Mutex::new(None);

/// Dipanggil saat FalDesk dibuka lagi selagi yang ini berjalan.
pub fn when_opened(f: impl Fn() + Send + 'static) { *ON_OPEN.lock().unwrap() = Some(Box::new(f)); }

/// `false` bila aplikasi sudah terbuka. `show`: munculkan jendelanya ke depan.
pub fn first_instance(title: &str, show: bool) -> bool {
    // SAFETY: hanya membaca angka.
    let Ok(at) = SocketAddr::from_abstract_name(format!("faldesk-{}-{title}", unsafe { libc::getuid() })) else { return true };
    let Ok(l) = UnixListener::bind_addr(&at) else {
        if show { let _ = UnixStream::connect_addr(&at); }
        return false;
    };
    std::thread::spawn(move || for c in l.incoming() { if c.is_ok() && let Some(f) = &*ON_OPEN.lock().unwrap() { f(); } });
    true
}

pub fn alert(title: &str, text: &str) { eprintln!("{title}: {text}"); crate::pick::tell(title, text); }

// ---------------------------------------------------------------- jendela

/// Untuk dipegang thread lain.
#[derive(Clone)]
pub struct Window { conn: Arc<RustConnection>, frame: u32, kind: Atom, pub video: isize }

const REFRESH: u32 = 1;
/// Sesinya sudah berakhir, jadi jendela ditutup tanpa bertanya.
const ENDED: u32 = 2;

impl Window {
    pub fn refresh(&self) { self.post(REFRESH); }
    pub fn close(&self) { self.post(ENDED); }
    fn post(&self, what: u32) {
        let _ = self.conn.send_event(false, self.frame, EventMask::NO_EVENT, ClientMessageEvent::new(32, self.frame, self.kind, [what, 0, 0, 0, 0]));
        let _ = self.conn.flush();
    }
}

x11rb::atom_manager! {
    Atoms: AtomsCookie { FALDESK_KABAR, UTF8_STRING, WM_PROTOCOLS, WM_DELETE_WINDOW, _NET_WM_NAME, _NET_WM_STATE, _NET_WM_STATE_FULLSCREEN, _NET_WM_STATE_DEMANDS_ATTENTION, }
}

const BACK: Rgb = [22, 24, 29];
const HOVER: Rgb = [43, 47, 56];
const DOWN: Rgb = [55, 60, 71];
const TEXT: Rgb = [241, 242, 244];
const DIM: Rgb = [163, 169, 181];
const GOOD: Rgb = [60, 203, 127];
const WARN: Rgb = [240, 162, 59];
const END: Rgb = [196, 49, 46];
/// Tinggi bilah dalam piksel 96 dpi.
const BAR: i32 = 44;
const MENU: [&str; 4] = ["Kirim file...", "Kirim folder...", "Ambil file dari PC itu...", "Ambil folder dari PC itu..."];
const ROW: i32 = 34;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit { Full, End, File, Act(Lane, Act) }

pub struct Session {
    conn: Arc<RustConnection>, atoms: Atoms, root: u32, frame: u32, video: u32, gc: u32,
    size: (i32, i32), dpi: i32, plain: Type, bold: Type,
    bar: Bar, screen: VideoSize, send: Box<dyn Fn(Input)>, click: Arc<dyn Fn(Click) + Send + Sync>,
    full: bool, shown: bool, hide_at: Option<Instant>, hover: Option<Hit>, pressed: Option<Hit>, hits: Vec<(Hit, Rect)>,
    /// Pilihan di bawah tombol File, dan baris yang ditunjuk.
    menu: Option<(u32, Option<usize>)>,
    /// Transfer file sedang berjalan; PC tujuan menawarkan file dan belum dijawab.
    busy: bool, asked: bool,
}

/// Skala tampilan dari pengaturan desktop.
fn dpi(c: &RustConnection) -> i32 { x11rb::resource_manager::new_from_default(c).ok().and_then(|d| d.get_value::<f64>("Xft.dpi", "").ok().flatten()).map_or(96, |v| (v as i32).clamp(96, 384)) }

/// Membuat jendela seukuran video bila muat, paling besar 88% layar.
pub fn create(title: &str, (vw, vh): (u32, u32), bar: Bar, screen: VideoSize, send: impl Fn(Input) + 'static, click: impl Fn(Click) + Send + Sync + 'static) -> Result<Session> {
    let (c, s) = connect()?;
    check_format(&c, &s)?;
    let atoms = Atoms::new(&c)?.reply()?;
    let dpi = dpi(&c);
    let area = c.randr_get_monitors(s.root, true).ok().and_then(|r| r.reply().ok()).and_then(|r| r.monitors.into_iter().max_by_key(|m| m.primary));
    let (aw, ah) = area.map_or((s.width_in_pixels, s.height_in_pixels), |m| (m.width, m.height));
    let top = BAR * dpi / 96;
    let k = 1f64.min(aw as f64 * 0.88 / vw as f64).min((ah as f64 * 0.88 - top as f64) / vh as f64);
    let size = (((vw as f64 * k) as i32).max(480), ((vh as f64 * k) as i32).max(200) + top);
    let (frame, video, gc) = (c.generate_id()?, c.generate_id()?, c.generate_id()?);
    let events = EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY | EventMask::KEY_PRESS | EventMask::KEY_RELEASE | EventMask::FOCUS_CHANGE
        | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION | EventMask::LEAVE_WINDOW;
    c.create_window(s.root_depth, frame, s.root, 0, 0, size.0 as u16, size.1 as u16, 0, WindowClass::INPUT_OUTPUT, s.root_visual, &CreateWindowAux::new().event_mask(events))?.check()?;
    let inside = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION;
    c.create_window(s.root_depth, video, frame, 0, top as i16, size.0 as u16, (size.1 - top) as u16, 0, WindowClass::INPUT_OUTPUT, s.root_visual, &CreateWindowAux::new().background_pixel(s.black_pixel).event_mask(inside))?.check()?;
    c.create_gc(gc, frame, &CreateGCAux::new())?;
    c.change_property8(PropMode::REPLACE, frame, atoms._NET_WM_NAME, atoms.UTF8_STRING, title.as_bytes())?;
    c.change_property8(PropMode::REPLACE, frame, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes())?;
    c.change_property8(PropMode::REPLACE, frame, AtomEnum::WM_CLASS, AtomEnum::STRING, b"faldesk\0FalDesk\0")?;
    c.change_property32(PropMode::REPLACE, frame, atoms.WM_PROTOCOLS, AtomEnum::ATOM, &[atoms.WM_DELETE_WINDOW])?;
    WmSizeHints { min_size: Some((420 * dpi / 96, 300 * dpi / 96)), ..Default::default() }.set_normal_hints(&c, frame)?;
    // Tanpa ini tombol yang ditahan terlihat seperti dilepas dan ditekan lagi berulang-ulang.
    if c.xkb_use_extension(1, 0)?.reply().is_ok() {
        let on = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
        let _ = c.xkb_per_client_flags(xkb::ID::USE_CORE_KBD.into(), on, on, xkb::BoolCtrl::default(), xkb::BoolCtrl::default(), xkb::BoolCtrl::default())?.reply();
    }
    c.map_window(video)?;
    c.map_window(frame)?;
    c.flush()?;
    let px = |v: f32| v * dpi as f32 / 96.0;
    Ok(Session {
        conn: Arc::new(c), atoms, root: s.root, frame, video, gc, size, dpi, plain: Type::new(false, px(13.0)), bold: Type::new(true, px(13.0)),
        bar, screen, send: Box::new(send), click: Arc::new(click), full: false, shown: true, hide_at: None, hover: None, pressed: None, hits: vec![], menu: None, busy: false, asked: false,
    })
}

impl Session {
    pub fn window(&self) -> Window { Window { conn: self.conn.clone(), frame: self.frame, kind: self.atoms.FALDESK_KABAR, video: self.video as isize } }

    fn p(&self, v: i32) -> i32 { v * self.dpi / 96 }
    fn height(&self) -> i32 { if self.shown { self.p(BAR) } else { 0 } }

    /// Menjalankan jendela di thread ini sampai ditutup. Melepas `self` mengakhiri sesinya.
    pub fn run(mut self) -> Result<()> {
        loop {
            while let Some(e) = self.conn.poll_for_event().context("server X berhenti")? { if !self.on(e)? { return Ok(()); } }
            let now = Instant::now();
            if self.hide_at.is_some_and(|t| t <= now) { self.maybe_hide()?; }
            wait(&self.conn, self.hide_at.map_or(Duration::from_secs(60), |t| t.saturating_duration_since(now)));
        }
    }

    /// `false` bila jendelanya selesai.
    fn on(&mut self, e: Event) -> Result<bool> {
        match e {
            Event::ClientMessage(m) if m.type_ == self.atoms.FALDESK_KABAR => match m.data.as_data32()[0] { ENDED => return Ok(false), _ => self.news()? },
            Event::ClientMessage(m) if m.data.as_data32()[0] == self.atoms.WM_DELETE_WINDOW => return Ok(!self.may_close()),
            Event::DestroyNotify(d) if d.window == self.frame => return Ok(false),
            Event::ConfigureNotify(n) if n.window == self.frame => if self.size != (n.width as i32, n.height as i32) { self.size = (n.width as i32, n.height as i32); self.layout()?; },
            Event::Expose(x) if x.count == 0 => if self.menu.is_some_and(|m| m.0 == x.window) { self.draw_menu()? } else if x.window == self.frame { self.draw()? },
            Event::KeyPress(k) => self.key(k.detail, true),
            Event::KeyRelease(k) => self.key(k.detail, false),
            // Menu dan pintasan desktop meminjam keyboard sebentar; itu juga berarti tombolnya harus dilepas.
            Event::FocusOut(_) => { (self.send)(Input::ReleaseAll); (self.click)(Click::Front(false)); }
            Event::FocusIn(_) => (self.click)(Click::Front(true)),
            Event::LeaveNotify(l) if l.event == self.frame => if self.hover.take().is_some() { self.draw()?; },
            Event::MotionNotify(m) => self.motion(m)?,
            Event::ButtonPress(b) => return self.button(b, true),
            Event::ButtonRelease(b) => return self.button(b, false),
            _ => {}
        }
        Ok(true)
    }

    fn key(&self, code: u8, down: bool) { if let Some((scancode, extended)) = from_linux(code.saturating_sub(8) as u16) { (self.send)(Input::Key { scancode, extended, down }); } }

    fn motion(&mut self, m: MotionNotifyEvent) -> Result<()> {
        let (x, y) = (m.event_x as i32, m.event_y as i32);
        if let Some((w, row)) = self.menu { let now = if m.event == w { self.menu_row(x, y) } else { None }; if now != row { self.menu = Some((w, now)); self.draw_menu()?; } return Ok(()); }
        if m.event == self.video {
            if self.full && !self.shown && m.root_y <= 0 { self.peek(900)?; }
            self.point(x, y);
        } else if m.event == self.frame {
            let h = self.hit(x, y);
            if std::mem::replace(&mut self.hover, h) != h { self.draw()?; }
        }
        Ok(())
    }

    fn point(&self, x: i32, y: i32) { if let Some((x, y)) = to_host(self.screen.get(), (self.size.0 as u32, (self.size.1 - self.height()).max(1) as u32), x, y) { (self.send)(Input::MouseMove { x, y }); } }

    fn button(&mut self, b: ButtonPressEvent, down: bool) -> Result<bool> {
        let (x, y) = (b.event_x as i32, b.event_y as i32);
        if let Some((w, _)) = self.menu {
            if !down { return Ok(true); }
            let row = if b.event == w { self.menu_row(x, y) } else { None };
            self.close_menu()?;
            if let Some(n) = row { self.pick(n); }
            return Ok(true);
        }
        if b.event == self.video {
            self.point(x, y);
            let button = match b.detail {
                1 => Button::Left, 2 => Button::Middle, 3 => Button::Right, 8 => Button::X1, 9 => Button::X2,
                n @ 4..=7 => {
                    if down { (self.send)(match n { 4 => Input::Wheel { dx: 0, dy: 120 }, 5 => Input::Wheel { dx: 0, dy: -120 }, 6 => Input::Wheel { dx: -120, dy: 0 }, _ => Input::Wheel { dx: 120, dy: 0 } }); }
                    return Ok(true);
                }
                _ => return Ok(true),
            };
            (self.send)(Input::MouseButton { button, down });
            return Ok(true);
        }
        if b.detail != 1 { return Ok(true); }
        if down { self.pressed = self.hit(x, y); self.draw()?; return Ok(true); }
        let hit = self.pressed.take().filter(|p| self.hit(x, y) == Some(*p));
        self.draw()?;
        match hit {
            Some(Hit::Full) => self.toggle_full()?,
            Some(Hit::End) => return Ok(!self.may_close()),
            Some(Hit::File) => self.open_menu()?,
            Some(Hit::Act(l, a)) => (self.click)(Click::Act(l, a)),
            None => {}
        }
        Ok(true)
    }

    fn hit(&self, x: i32, y: i32) -> Option<Hit> { self.hits.iter().find(|(_, r)| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)).map(|h| h.0) }

    /// Bertanya dulu bila masih ada file yang berpindah. Jawabannya datang lewat `ENDED`.
    fn may_close(&self) -> bool {
        if !self.busy { return true; }
        let w = self.window();
        std::thread::spawn(move || if crate::pick::confirm("Putuskan sesi?", "Transfer file belum selesai dan akan dibatalkan.", "Putuskan") { w.close(); });
        false
    }

    fn news(&mut self) -> Result<()> {
        let (busy, asked) = { let i = self.bar.0.lock().unwrap(); (offers(&i.moving, Act::Stop), offers(&i.moving, Act::Accept)) };
        // Hasilnya juga harus terlihat di layar penuh.
        if std::mem::replace(&mut self.busy, busy) && !busy { self.peek(4000)?; }
        if !std::mem::replace(&mut self.asked, asked) && asked {
            self.peek(700)?;
            self.state(self.atoms._NET_WM_STATE_DEMANDS_ATTENTION, true)?;
        }
        self.draw()
    }

    fn state(&self, what: Atom, on: bool) -> Result<()> {
        let m = ClientMessageEvent::new(32, self.frame, self.atoms._NET_WM_STATE, [on as u32, what, 0, 1, 0]);
        self.conn.send_event(false, self.root, EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT, m)?;
        Ok(())
    }

    // ------------------------------------------------------------ bilah

    fn layout(&mut self) -> Result<()> {
        let top = self.height();
        self.conn.configure_window(self.video, &ConfigureWindowAux::new().x(0).y(top).width(self.size.0.max(1) as u32).height((self.size.1 - top).max(1) as u32))?;
        self.draw()
    }

    fn toggle_full(&mut self) -> Result<()> {
        self.full = !self.full;
        self.state(self.atoms._NET_WM_STATE_FULLSCREEN, self.full)?;
        self.shown = true;
        // Tetap terlihat sebentar supaya orang tahu bilahnya ada di atas.
        self.hide_at = self.full.then(|| Instant::now() + Duration::from_millis(2500));
        self.layout()
    }

    /// Bilah yang tersembunyi di layar penuh dimunculkan sebentar, supaya kabarnya terlihat.
    fn peek(&mut self, ms: u64) -> Result<()> {
        if !self.full { return Ok(()); }
        self.hide_at = Some(Instant::now() + Duration::from_millis(ms));
        if !std::mem::replace(&mut self.shown, true) { self.layout()?; }
        Ok(())
    }

    fn maybe_hide(&mut self) -> Result<()> {
        let p = self.conn.query_pointer(self.frame)?.reply()?;
        // Tawaran yang belum dijawab tidak boleh hilang dari pandangan.
        if self.full && ((0..=self.height()).contains(&(p.win_y as i32)) || self.asked || self.menu.is_some()) { self.hide_at = Some(Instant::now() + Duration::from_millis(700)); return Ok(()); }
        self.hide_at = None;
        if self.full { (self.shown, self.hover) = (false, None); self.layout()?; }
        Ok(())
    }

    fn put(&self, to: u32, c: &Canvas) -> Result<()> { put(&self.conn, to, self.gc, (c.w as u16, c.h as u16), &c.px) }

    fn draw(&mut self) -> Result<()> {
        let (w, h) = (self.size.0, self.height());
        if h == 0 || w <= 0 { self.hits.clear(); return Ok(()); }
        let p = |v: i32| v * self.dpi / 96;
        let mut c = Canvas::new(w, h, BACK);
        let mut hits = vec![];
        let i = self.bar.0.lock().unwrap();
        // Kanan: tombol. Di jendela sempit cukup ikonnya.
        let wide = w >= p(if i.moving.iter().flatten().count() == 2 { 900 } else { 620 });
        let mut right = w - p(8);
        for (hit, label) in [(Hit::End, "Putuskan"), (Hit::Full, if self.full { "Keluar layar penuh" } else { "Layar penuh" }), (Hit::File, "File")] {
            if hit == Hit::File && !i.files { continue; }
            let tw = if wide { self.plain.width(label) + p(8) } else { 0 };
            let r = Rect { left: right - tw - p(37), top: p(6), right, bottom: h - p(6) };
            let (hot, down) = (self.hover == Some(hit), self.pressed == Some(hit));
            if hot || down { c.round(r, p(6) as f32, if hit == Hit::End { END } else if down { DOWN } else { HOVER }); }
            icon(&mut c, hit, (r.left + p(18), h / 2), p(5) as f32, self.dpi as f32 / 96.0, TEXT);
            if wide { self.plain.write(&mut c, label, r.left + p(33), r, TEXT); }
            hits.push((hit, r));
            right = r.left - p(4);
        }
        // Kiri: titik status, nama, jalur. Dipotong sebelum menabrak tombol.
        let line = Rect { left: 0, top: 0, right: right - p(8), bottom: h };
        let (r, y) = (p(4), h / 2);
        c.round(Rect { left: p(16), top: y - r, right: p(16) + 2 * r, bottom: y + r }, r as f32, if i.tone == Tone::Good { GOOD } else { WARN });
        let mut x = p(34);
        if self.full { self.bold.write(&mut c, &i.name, x, line, TEXT); x += self.bold.width(&i.name) + p(14); }
        // Kabar transfer lebih penting daripada jalurnya, dan dipendekkan bila tidak muat.
        let news: Vec<(Lane, &Moving)> = LANES.into_iter().filter_map(|l| Some((l, i.moving[l as usize].as_ref()?))).collect();
        let label = |a: Act| match a { Act::Show => "Tunjukkan", Act::Accept => "Terima", Act::Stop | Act::Refuse => "" };
        let span = |a: Act| match label(a) { "" => p(30), s => self.plain.width(s) + p(20) };
        let acts = |m: &Moving| m.acts.iter().map(|a| span(*a)).sum::<i32>() + if m.acts.is_empty() { 0 } else { p(8) };
        let need = |brief: bool| news.iter().map(|(_, m)| self.plain.width(if brief { &m.brief } else { &m.text }) + acts(m) + p(18)).sum::<i32>();
        let brief = need(false) > line.right - x;
        let status = self.plain.width(&i.status) + p(14);
        if need(brief) + status <= line.right - x || news.is_empty() {
            self.plain.write(&mut c, &i.status, x, line, if i.tone == Tone::Good { DIM } else { WARN });
            x += status;
        }
        for (k, (l, m)) in news.iter().enumerate() {
            let (from, t) = (x, if brief { &m.brief } else { &m.text });
            let end = x + self.plain.width(t).min((line.right - x) / (news.len() - k) as i32 - acts(m)).max(0);
            self.plain.write(&mut c, t, x, Rect { right: end, ..line }, if m.tone == Tone::Good { TEXT } else { WARN });
            x = end + if m.acts.is_empty() { 0 } else { p(8) };
            for a in m.acts {
                let (r, hit) = (Rect { left: x, top: p(7), right: x + span(*a), bottom: h - p(7) }, Hit::Act(*l, *a));
                if self.hover == Some(hit) { c.round(r, p(6) as f32, if self.pressed == Some(hit) { DOWN } else { HOVER }); }
                match label(*a) { "" => icon(&mut c, Hit::End, ((r.left + r.right) / 2, h / 2), p(5) as f32, self.dpi as f32 / 96.0, DIM), s => self.plain.write(&mut c, s, r.left + p(10), r, GOOD) }
                hits.push((hit, r));
                x = r.right;
            }
            // Satu kiriman memakai seluruh lebar jendela; dua, masing-masing di bawah kabarnya.
            let (left, right) = if news.len() == 1 { (0, w) } else { (from, x) };
            if let Some(part) = m.part { c.fill(Rect { left, top: h - p(2), right: left + ((right - left) as f32 * part) as i32, bottom: h }, GOOD); }
            x += p(18);
        }
        if news.is_empty() && i.view_only && x < line.right { self.plain.write(&mut c, "Hanya melihat", x, line, DIM); }
        drop(i);
        self.hits = hits;
        self.put(self.frame, &c)
    }

    // ------------------------------------------------------------ menu File

    /// Yang dicentang memakai tanda di depannya; `None` bila PC tujuan tidak mengenalnya.
    fn rush(&self) -> Option<bool> { self.bar.0.lock().unwrap().rush }
    fn menu_items(&self) -> Vec<&'static str> { MENU.into_iter().chain(self.rush().map(|_| RUSH)).collect() }

    fn menu_size(&self) -> (i32, i32) {
        let all = self.menu_items();
        // Di kanan ada tempat untuk tanda centangnya.
        (all.iter().map(|t| self.plain.width(t)).max().unwrap_or(0) + self.p(if all.len() > MENU.len() { 60 } else { 32 }), self.p(ROW) * all.len() as i32 + self.p(8))
    }

    fn menu_row(&self, x: i32, y: i32) -> Option<usize> {
        let (w, n) = (self.menu_size().0, (y - self.p(4)).div_euclid(self.p(ROW)));
        ((0..w).contains(&x) && (0..self.menu_items().len() as i32).contains(&n)).then_some(n as usize)
    }

    fn open_menu(&mut self) -> Result<()> {
        let Some(r) = self.hits.iter().find(|h| h.0 == Hit::File).map(|h| h.1) else { return Ok(()) };
        let ((w, h), id) = (self.menu_size(), self.conn.generate_id()?);
        let at = self.conn.translate_coordinates(self.frame, self.root, r.left as i16, self.height() as i16)?.reply()?;
        let look = CreateWindowAux::new().override_redirect(1).event_mask(EventMask::EXPOSURE | EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE);
        self.conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, id, self.root, at.dst_x, at.dst_y, w as u16, h as u16, 0, WindowClass::INPUT_OUTPUT, x11rb::COPY_FROM_PARENT, &look)?;
        self.conn.map_window(id)?;
        // Klik di luar menu, juga di aplikasi lain, menutupnya.
        self.conn.grab_pointer(true, id, EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION, GrabMode::ASYNC, GrabMode::ASYNC, x11rb::NONE, x11rb::NONE, x11rb::CURRENT_TIME)?.reply()?;
        self.menu = Some((id, None));
        Ok(())
    }

    fn close_menu(&mut self) -> Result<()> {
        let Some((id, _)) = self.menu.take() else { return Ok(()) };
        self.conn.ungrab_pointer(x11rb::CURRENT_TIME)?;
        self.conn.destroy_window(id)?;
        self.hover = None;
        self.draw()
    }

    fn draw_menu(&self) -> Result<()> {
        let Some((id, hot)) = self.menu else { return Ok(()) };
        let (w, h) = self.menu_size();
        let mut c = Canvas::new(w, h, DOWN);
        c.fill(Rect { left: 1, top: 1, right: w - 1, bottom: h - 1 }, BACK);
        for (n, t) in self.menu_items().into_iter().enumerate() {
            let top = self.p(4) + n as i32 * self.p(ROW);
            let r = Rect { left: self.p(4), top, right: w - self.p(4), bottom: top + self.p(ROW) };
            if hot == Some(n) { c.round(r, self.p(6) as f32, HOVER); }
            self.plain.write(&mut c, t, self.p(16), r, TEXT);
            if n == MENU.len() && self.rush() == Some(true) {
                let (x, y, k) = ((w - self.p(22)) as f32, ((r.top + r.bottom) / 2) as f32, self.dpi as f32 / 96.0);
                for (a, b) in [((-5.0, 0.0), (-1.5, 3.5)), ((-1.5, 3.5), (5.0, -4.0))] { c.line((x + a.0 * k, y + a.1 * k), (x + b.0 * k, y + b.1 * k), 1.6 * k, GOOD); }
            }
        }
        self.put(id, &c)
    }

    fn pick(&self, n: usize) {
        let click = self.click.clone();
        match n {
            0 | 1 => crate::pick::choose_then(n == 1, "Kirim ke PC tujuan", move |p| click(Click::Wish(Wish::Send(p)))),
            2 | 3 => click(Click::Wish(Wish::Fetch { folder: n == 3 })),
            _ => if let Some(on) = self.rush() { click(Click::Rush(!on)) },
        }
    }
}

/// Mengirim gambar lewat soket, dipotong sebesar yang diterima server.
pub(crate) fn put(c: &RustConnection, to: u32, gc: u32, (w, h): (u16, u16), px: &[u8]) -> Result<()> {
    let depth = c.setup().roots.first().map_or(24, |s| s.root_depth);
    let row = w as usize * 4;
    let rows = ((c.maximum_request_bytes() - 64) / row).clamp(1, h.max(1) as usize);
    for (n, part) in px.chunks(rows * row).enumerate() { c.put_image(ImageFormat::Z_PIXMAP, to, gc, w, (part.len() / row) as u16, 0, (n * rows) as i16, 0, depth, part)?; }
    Ok(c.flush()?)
}

fn icon(c: &mut Canvas, what: Hit, (x, y): (i32, i32), r: f32, thick: f32, color: Rgb) {
    let (x, y, thick) = (x as f32, y as f32, thick.max(1.0) * 1.2);
    let mut line = |a: (f32, f32), b: (f32, f32)| c.line((x + a.0 * r, y + a.1 * r), (x + b.0 * r, y + b.1 * r), thick, color);
    match what {
        Hit::End | Hit::Act(..) => { line((-0.9, -0.9), (0.9, 0.9)); line((0.9, -0.9), (-0.9, 0.9)); }
        Hit::Full => for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] { line((sx, sy), (sx * 0.3, sy)); line((sx, sy), (sx, sy * 0.3)); },
        Hit::File => {
            line((-0.8, -1.1), (0.3, -1.1)); line((0.3, -1.1), (0.8, -0.6)); line((0.8, -0.6), (0.8, 1.1));
            line((0.8, 1.1), (-0.8, 1.1)); line((-0.8, 1.1), (-0.8, -1.1));
        }
    }
}
