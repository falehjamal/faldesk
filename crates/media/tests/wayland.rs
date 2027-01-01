//! Tangkapan dan input lewat portal, di desktop Wayland sungguhan. Yang menerima input
//! jendela X11 biasa lewat XWayland, jadi yang diperiksa memang sampai di aplikasi lain.
//!
//! `RF_KEEP`: berkas pengingat izinnya. Bila belum ada, seseorang harus menjawab dialog desktopnya.
#![cfg(target_os = "linux")]
use rf_media::capture::{Capture, Grab};
use rf_media::RECT;
use rf_media::input::Injector;
use rf_media::permit;
use rf_proto::msg::{Button, Input};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;

const COLORS: [u32; 3] = [0x3050c0, 0xc03020, 0x20a040];

struct Other { c: RustConnection, id: u32, root: u32 }

impl Other {
    fn open() -> Self {
        let (c, n) = x11rb::connect(None).unwrap();
        let (root, id) = (c.setup().roots[n].root, c.generate_id().unwrap());
        let look = CreateWindowAux::new().background_pixel(COLORS[0]).event_mask(EventMask::KEY_PRESS | EventMask::KEY_RELEASE | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE);
        c.create_window(x11rb::COPY_DEPTH_FROM_PARENT, id, root, 100, 100, 600, 400, 0, WindowClass::INPUT_OUTPUT, x11rb::COPY_FROM_PARENT, &look).unwrap();
        c.map_window(id).unwrap();
        c.flush().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        Self { c, id, root }
    }
    fn paint(&self, color: u32) {
        self.c.change_window_attributes(self.id, &ChangeWindowAttributesAux::new().background_pixel(color)).unwrap();
        self.c.clear_area(false, self.id, 0, 0, 0, 0).unwrap();
        self.c.flush().unwrap();
    }
    fn middle(&self) -> (i32, i32) { let p = self.c.translate_coordinates(self.id, self.root, 300, 200).unwrap().reply().unwrap(); (p.dst_x as i32, p.dst_y as i32) }
    fn events(&self) -> Vec<Event> { std::thread::sleep(Duration::from_millis(400)); std::iter::from_fn(|| self.c.poll_for_event().unwrap()).collect() }
}

fn cpu() -> Duration {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `t` hidup selama pemanggilan.
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) };
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

/// Memakai izin yang diingat, atau memintanya.
fn allow() {
    if let Some(k) = std::env::var_os("RF_KEEP") { let _ = permit::KEEP.set(k.into()); }
    let t = Instant::now();
    while !permit::possible() { assert!(t.elapsed() < Duration::from_secs(10), "portalnya tidak bisa"); std::thread::sleep(Duration::from_millis(50)); }
    println!("sudah diizinkan: {}", permit::screen());
    if !permit::screen() {
        permit::ask_screen();
        let t = Instant::now();
        while !permit::screen() { assert!(t.elapsed() < Duration::from_secs(40), "tidak ada yang mengizinkan"); std::thread::sleep(Duration::from_millis(100)); }
    }
}

#[test]
#[ignore = "butuh desktop Wayland, dan menggerakkan mouse serta keyboard sungguhan"]
fn a_wayland_desktop_is_seen_and_controlled() {
    let _ = tracing_subscriber::fmt().with_env_filter(std::env::var("RUST_LOG").unwrap_or("warn,zbus=error".into())).with_ansi(false).try_init();
    allow();
    assert!(permit::input(), "mouse dan keyboard tidak diizinkan");

    let t = Instant::now();
    let (gpu, mut cap) = Capture::open(0).unwrap();
    println!("terbuka {:?} dalam {:?}", cap.size(), t.elapsed());
    let other = Other::open();
    let (at, r) = (other.middle(), cap.desktop_rect().unwrap());
    let seen = |cap: &Capture| { let px = gpu.read_bgra(cap.texture(), 0, 0).unwrap(); let i = (at.1 as u32 * cap.size().0 + at.0 as u32) as usize * 4; u32::from_le_bytes(px[i..i + 4].try_into().unwrap()) & 0xffffff };
    for color in COLORS {
        other.paint(color);
        let t = Instant::now();
        while seen(&cap) != color { assert!(t.elapsed() < Duration::from_secs(3), "{color:x} terlihat {:x}", seen(&cap)); cap.grab(&gpu, Duration::from_millis(50)).unwrap(); }
        println!("warna baru terlihat setelah {:?}", t.elapsed());
    }

    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(2) { cap.grab(&gpu, Duration::from_millis(100)).unwrap(); }
    let (t, busy, mut n) = (Instant::now(), cpu(), 0);
    while t.elapsed() < Duration::from_secs(2) { n += (cap.grab(&gpu, Duration::from_millis(20)).unwrap() != Grab::Same) as u32; }
    println!("dua detik diam: {n} gambar, CPU {:?}", cpu() - busy);
    let (t, mut n, mut k) = (Instant::now(), 0, 0);
    while t.elapsed() < Duration::from_secs(2) { other.paint(COLORS[k % 3]); k += 1; n += (cap.grab(&gpu, Duration::from_millis(20)).unwrap() == Grab::New) as u32; }
    println!("{} gambar per detik", n / 2);

    let spot = |r: RECT, at: (i32, i32)| Input::MouseMove { x: ((at.0 - r.left) * 65535 / (r.right - r.left - 1)) as u16, y: ((at.1 - r.top) * 65535 / (r.bottom - r.top - 1)) as u16 };
    let mut i = Injector::new(r);
    // Di desktop tanpa mouse sama sekali, XWayland baru mengenal mouse setelah gerakan pertama.
    let t = Instant::now();
    while !(rf_media::input::cursor().0.abs_diff(at.0) <= 1 && rf_media::input::cursor().1.abs_diff(at.1) <= 1) {
        assert!(t.elapsed() < Duration::from_secs(5), "kursor tidak sampai: {:?}", rf_media::input::cursor());
        i.apply(spot(r, at));
        std::thread::sleep(Duration::from_millis(20));
        i.apply(spot(r, (at.0 + 9, at.1)));
        std::thread::sleep(Duration::from_millis(20));
        i.apply(spot(r, at));
        std::thread::sleep(Duration::from_millis(40));
    }
    println!("kursor sampai setelah {:?}", t.elapsed());
    std::thread::sleep(Duration::from_millis(300));
    other.events();
    i.apply(spot(r, at));
    std::thread::sleep(Duration::from_millis(100));
    for button in [Button::Left, Button::Right, Button::Middle, Button::X1, Button::X2] { for down in [true, false] { i.apply(Input::MouseButton { button, down }); } }
    for (dx, dy) in [(0, -60), (0, -60), (0, 120), (120, 0), (-120, 0)] { i.apply(Input::Wheel { dx, dy }); }
    let got = other.events();
    let pressed: Vec<u8> = got.iter().filter_map(|e| if let Event::ButtonPress(b) = e { Some(b.detail) } else { None }).collect();
    let place = got.iter().find_map(|e| if let Event::ButtonPress(b) = e { Some((b.root_x as i32, b.root_y as i32)) } else { None });
    println!("mouse {pressed:?} di {place:?}, seharusnya {at:?}");
    assert_eq!(pressed, [1, 3, 2, 8, 9, 5, 4, 7, 6], "kiri, kanan, tengah, samping, lalu roda ke bawah, atas, kanan, kiri");
    assert!(place.is_some_and(|p| (p.0 - at.0).abs() <= 1 && (p.1 - at.1).abs() <= 1));

    // Ctrl kanan, Alt+A, lalu panah yang dibiarkan tertahan saat sesinya berakhir.
    let key = |scancode, extended, down| Input::Key { scancode, extended, down };
    for k in [key(0x1D, true, true), key(0x1D, true, false), key(0x1E, false, true), key(0x1E, false, false), key(0x48, true, true), key(0x48, true, true)] { i.apply(k); }
    drop(i);
    let keys: Vec<(u8, bool)> = other.events().iter().filter_map(|e| match e { Event::KeyPress(k) => Some((k.detail - 8, true)), Event::KeyRelease(k) => Some((k.detail - 8, false)), _ => None }).collect();
    println!("tombol {keys:?}");
    assert_eq!(keys[..5], [(97, true), (97, false), (30, true), (30, false), (103, true)]);
    assert_eq!(keys.last(), Some(&(103, false)), "panah masih tertahan");

    let mut i = Injector::new(r);
    let mut typed = vec![];
    for c in "aB?é€Ω😀".chars() {
        i.apply(Input::Text(c));
        for e in other.events() {
            if let Event::KeyPress(k) = e {
                let m = other.c.get_keyboard_mapping(k.detail, 1).unwrap().reply().unwrap().keysyms;
                let s = m.get(usize::from(u16::from(k.state) & 1)).copied().unwrap_or(0);
                if !(0xffe1..=0xffee).contains(&s) && s != 0xfe03 { typed.push((c, format!("{s:x}"), u16::from(k.state))); }
            }
        }
    }
    println!("huruf {typed:?}");
}

/// Tamu baru datang tepat saat yang lama pergi: gambarnya harus tetap segera ada.
#[test]
#[ignore = "butuh desktop Wayland"]
fn a_new_guest_sees_the_screen_while_the_last_one_leaves() {
    allow();
    let mut old = Capture::open(0).unwrap().1;
    for wait in [0, 5, 10, 20, 40, 60, 80, 100] {
        let leave = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(wait)); drop(old); });
        let t = Instant::now();
        old = Capture::open(0).unwrap().1;
        println!("yang lama pergi setelah {wait} ms, yang baru melihat setelah {:?}", t.elapsed());
        assert!(t.elapsed() < Duration::from_secs(3));
        leave.join().unwrap();
    }
}

/// Isi clipboard milik aplikasi Wayland murni, lewat `wl-clipboard`.
#[test]
#[ignore = "butuh desktop Wayland dan wl-clipboard, dan mengganti isi clipboard"]
fn the_clipboard_crosses_to_wayland_apps() {
    use rf_media::clip;
    use rf_proto::files::Kind;
    use std::process::{Command, Stdio};
    let before = clip::count();
    std::thread::sleep(Duration::from_secs(1));
    for text in ["dari aplikasi é", "salinan kedua"] {
        let was = clip::count();
        assert!(Command::new("wl-copy").arg(text).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success());
        let t = Instant::now();
        while clip::count() == was { assert!(t.elapsed() < Duration::from_secs(3), "salinannya tidak dikabarkan"); std::thread::sleep(Duration::from_millis(10)); }
        println!("dikabarkan setelah {:?}", t.elapsed());
        assert_eq!(clip::read().unwrap(), Some((Kind::Text, text.as_bytes().to_vec())));
    }
    clip::write(Kind::Text, "dari pengendali Ω".as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let out = Command::new("wl-paste").arg("-n").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "dari pengendali Ω", "{}", String::from_utf8_lossy(&out.stderr));
    assert_ne!(clip::count(), before);
}
