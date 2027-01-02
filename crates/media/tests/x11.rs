//! Tangkapan, input, dan jendela sesi di server X sungguhan. Menggerakkan mouse dan
//! keyboard, jadi di CI dijalankan di Xvfb dengan openbox.
#![cfg(target_os = "linux")]
use anyhow::Result;
use rf_media::capture::{Capture, Grab};
use rf_media::gpu::{Gpu, RECT};
use rf_media::input::{Injector, cursor};
use rf_media::window::{Bar, Click, VideoSize, create};
use rf_media::{Texture, decoder::Decoder, pipeline::Pipeline, render::Presenter};
use rf_proto::msg::{Button, Input};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;

const COLORS: [u32; 3] = [0x3050c0, 0xc03020, 0x20a040];

/// Menunggu sampai jendela `id` tampil dan dipakai. Pengelola jendela yang mengurusnya, dan di
/// komputer yang sibuk itu bisa makan waktu beberapa detik. `false` bila tidak pernah.
fn ready(c: &RustConnection, root: u32, id: u32) -> Result<bool> {
    let (began, mut last) = (Instant::now(), None);
    while began.elapsed() < Duration::from_secs(20) {
        let (p, focus) = (c.translate_coordinates(id, root, 0, 0)?.reply()?, c.get_input_focus()?.reply()?.focus);
        let now = (c.get_window_attributes(id)?.reply()?.map_state == MapState::VIEWABLE && (focus == id || focus == u32::from(InputFocus::POINTER_ROOT))).then_some((p.dst_x, p.dst_y));
        // Dua kali di tempat yang sama: bingkainya sudah terpasang.
        if now.is_some() && now == last { return Ok(true); }
        last = now;
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(false)
}

/// Jendela biasa milik aplikasi lain.
struct Other { c: RustConnection, id: u32, root: u32 }

impl Other {
    fn open() -> Result<Self> {
        let (c, n) = x11rb::connect(None)?;
        let (root, id) = (c.setup().roots[n].root, c.generate_id()?);
        let look = CreateWindowAux::new().background_pixel(COLORS[0]).event_mask(EventMask::KEY_PRESS | EventMask::KEY_RELEASE | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE);
        c.create_window(x11rb::COPY_DEPTH_FROM_PARENT, id, root, 100, 100, 600, 400, 0, WindowClass::INPUT_OUTPUT, x11rb::COPY_FROM_PARENT, &look)?;
        c.map_window(id)?;
        c.flush()?;
        anyhow::ensure!(ready(&c, root, id)?, "jendela uji tidak pernah tampil");
        Ok(Self { c, id, root })
    }
    fn paint(&self, color: u32) -> Result<()> {
        self.c.change_window_attributes(self.id, &ChangeWindowAttributesAux::new().background_pixel(color))?;
        self.c.clear_area(false, self.id, 0, 0, 0, 0)?;
        Ok(self.c.flush()?)
    }
    fn middle(&self) -> Result<(i32, i32)> { let p = self.c.translate_coordinates(self.id, self.root, 300, 200)?.reply()?; Ok((p.dst_x as i32, p.dst_y as i32)) }
    fn events(&self) -> Vec<Event> {
        std::thread::sleep(Duration::from_millis(200));
        std::iter::from_fn(|| self.c.poll_for_event().unwrap()).collect()
    }
}

fn until(what: &str, mut ok: impl FnMut() -> bool) { let t = Instant::now(); while !ok() { assert!(t.elapsed() < Duration::from_secs(5), "tidak terjadi: {what}"); std::thread::sleep(Duration::from_millis(20)); } }

/// Satu titik di gambar yang benar-benar dikirim, setelah encode dan decode.
fn sent(t: &Texture, (x, y): (i32, i32)) -> [u8; 3] {
    let size = (t.size.0 & !1, t.size.1 & !1);
    let out = Pipeline::new(&Gpu, t.size, 20_000_000).unwrap().encode(t, 0, true, 20_000_000, 60, true).unwrap();
    let pic = Decoder::new(&Gpu).unwrap().decode(&out[0].data, 0).unwrap().remove(0);
    let mut v = rf_media::view::View::default();
    v.draw(&pic, size);
    let at = (y as u32 * size.0 + x as u32) as usize * 4;
    [v.px[at + 2], v.px[at + 1], v.px[at]]
}

fn is(c: [u8; 3], want: u32) -> bool { c.iter().zip([want >> 16, want >> 8, want]).all(|(a, b)| a.abs_diff(b as u8) < 12) }

#[test]
#[ignore = "membaca layar sungguhan"]
fn the_screen_is_seen_and_a_still_one_costs_nothing() {
    let other = Other::open().unwrap();
    let (gpu, mut cap) = Capture::open(0).unwrap();
    let at = other.middle().unwrap();
    for color in COLORS {
        other.paint(color).unwrap();
        until("perubahannya tertangkap", || cap.grab(&gpu, Duration::from_millis(50)).unwrap() == Grab::New && is(sent(cap.texture(), at), color));
    }
    while cap.grab(&gpu, Duration::from_millis(300)).unwrap() == Grab::New {}
    let (t, busy) = (Instant::now(), cpu());
    while t.elapsed() < Duration::from_secs(1) { assert_eq!(cap.grab(&gpu, Duration::from_millis(20)).unwrap(), Grab::Same); }
    let busy = cpu() - busy;
    println!("CPU selama satu detik diam: {busy:?}");
    assert!(busy < Duration::from_millis(50));
    let (t, mut n) = (Instant::now(), 0);
    while t.elapsed() < Duration::from_secs(1) { other.paint(COLORS[n % 3]).unwrap(); if cap.grab(&gpu, Duration::from_millis(20)).unwrap() == Grab::New { n += 1; } }
    println!("{n} tangkapan per detik");
    assert!(n >= 30);
}

fn cpu() -> Duration {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

fn screen() -> RECT { Capture::open(0).unwrap().1.desktop_rect().unwrap() }

/// Posisi piksel menjadi angka yang dikirim viewer.
fn spot(r: RECT, (x, y): (i32, i32)) -> Input { Input::MouseMove { x: ((x - r.left) * 65535 / (r.right - r.left - 1)) as u16, y: ((y - r.top) * 65535 / (r.bottom - r.top - 1)) as u16 } }

#[test]
#[ignore = "menggerakkan mouse dan keyboard sungguhan"]
fn mouse_keys_and_letters_arrive() {
    let (other, r) = (Other::open().unwrap(), screen());
    let mut i = Injector::new(r);
    let at = other.middle().unwrap();
    i.apply(spot(r, at));
    until("kursor sampai", || { let c = cursor(); (c.0 - at.0).abs() <= 1 && (c.1 - at.1).abs() <= 1 });
    for button in [Button::Left, Button::Right, Button::X1] { for down in [true, false] { i.apply(Input::MouseButton { button, down }); } }
    i.apply(Input::Wheel { dx: 0, dy: -60 });
    i.apply(Input::Wheel { dx: 0, dy: -60 });
    let pressed: Vec<u8> = other.events().iter().filter_map(|e| if let Event::ButtonPress(b) = e { Some(b.detail) } else { None }).collect();
    assert_eq!(pressed, [1, 3, 8, 5], "kiri, kanan, samping, lalu satu takik ke bawah");

    // Ctrl kanan, lalu panah yang dibiarkan tertahan saat sesinya berakhir.
    let key = |scancode, extended, down| Input::Key { scancode, extended, down };
    for k in [key(0x1D, true, true), key(0x1D, true, false), key(0x48, true, true), key(0x48, true, true)] { i.apply(k); }
    let map = |code: u8| other.c.get_keyboard_mapping(code, 1).unwrap().reply().unwrap().keysyms;
    drop(i);
    let keys: Vec<(u32, bool)> = other.events().iter().filter_map(|e| match e { Event::KeyPress(k) => Some((map(k.detail)[0], true)), Event::KeyRelease(k) => Some((map(k.detail)[0], false)), _ => None }).collect();
    assert_eq!((keys[0], keys[1], keys[2], keys.last()), ((0xffe4, true), (0xffe4, false), (0xff52, true), Some(&(0xff52, false))), "{keys:x?}");

    let mut i = Injector::new(r);
    let before = other.c.get_keyboard_mapping(8, 248).unwrap().reply().unwrap().keysyms;
    for c in "aB?éΩ😀é".chars() { i.apply(Input::Text(c)); }
    let typed: Vec<u32> = other.events().iter().filter_map(|e| if let Event::KeyPress(k) = e { let m = map(k.detail); Some(if u16::from(k.state) & 1 == 1 { m[1] } else { m[0] }) } else { None }).filter(|k| *k != 0xffe1).collect();
    assert_eq!(typed, [0x61, 0x42, 0x3f, 0xe9, 0x0100_03a9, 0x0101_f600, 0xe9]);
    drop(i);
    std::thread::sleep(Duration::from_millis(100));
    let sums = |k: &[u32]| k.iter().filter(|s| **s != 0).count();
    assert_eq!(sums(&other.c.get_keyboard_mapping(8, 248).unwrap().reply().unwrap().keysyms), sums(&before), "tata letak keyboardnya tidak kembali");
}

#[test]
#[ignore = "membuka jendela dan menggerakkan mouse sungguhan"]
fn the_session_window_shows_video_and_sends_input() {
    let (size, video) = ((1280, 720), VideoSize::default());
    video.set(size.0, size.1);
    let (tell, heard) = mpsc::channel();
    let (tell_click, clicks) = mpsc::channel();
    let (give, got) = mpsc::channel();
    let bar = Bar::new("PC Uji");
    bar.set("LAN  3 ms", rf_media::bar::Tone::Good);
    bar.set_access(true, true, None);
    let v = video.clone();
    let ui = std::thread::spawn(move || {
        let s = create("PC Uji", size, bar, v, move |i| { let _ = tell.send(i); }, move |c| { let _ = tell_click.send(c); }).unwrap();
        give.send(s.window()).unwrap();
        s.run().unwrap();
    });
    let w = got.recv().unwrap();
    let (c, n) = x11rb::connect(None).unwrap();
    let (root, id) = (c.setup().roots[n].root, w.video as u32);
    // Yang dipakai bingkainya, bukan jendela video di dalamnya.
    assert!(ready(&c, root, c.query_tree(id).unwrap().reply().unwrap().parent).unwrap(), "jendela sesi tidak pernah tampil");
    let px: Vec<u8> = [0xc0, 0x50, 0x30, 0xff].repeat((size.0 * size.1) as usize);
    let out = Pipeline::new(&Gpu, size, 20_000_000).unwrap().encode(&Texture::from_bgra(size, &px).unwrap(), 0, true, 20_000_000, 60, true).unwrap();
    let pic = Decoder::new(&Gpu).unwrap().decode(&out[0].data, 0).unwrap().remove(0);
    let mut show = Presenter::new(&Gpu, w.video).unwrap();
    show.present(&Gpu, &pic, size).unwrap();

    let g = c.get_geometry(id).unwrap().reply().unwrap();
    let to = |x: i16, y: i16| { let p = c.translate_coordinates(id, root, x, y).unwrap().reply().unwrap(); (p.dst_x as i32, p.dst_y as i32) };
    let (mid, r) = (to(g.width as i16 / 2, g.height as i16 / 2), screen());
    let (gpu, mut cap) = Capture::open(0).unwrap();
    until("videonya tampil", || { let _ = cap.grab(&gpu, Duration::from_millis(100)); is(sent(cap.texture(), mid), 0x3050c0) });
    if let Some(f) = std::env::var_os("RF_SHOT") { let _ = std::fs::write(f, c.get_image(ImageFormat::Z_PIXMAP, root, 0, 0, (r.right - r.left) as u16, (r.bottom - r.top) as u16, !0).unwrap().reply().unwrap().data); }

    let mut i = Injector::new(r);
    i.apply(spot(r, mid));
    i.apply(Input::MouseButton { button: Button::Left, down: true });
    i.apply(Input::MouseButton { button: Button::Left, down: false });
    for down in [true, false] { i.apply(Input::Key { scancode: 0x48, extended: true, down }); }
    std::thread::sleep(Duration::from_millis(300));
    let all: Vec<Input> = heard.try_iter().collect();
    let has = |w: Input| all.contains(&w);
    assert!(has(Input::MouseButton { button: Button::Left, down: true }) && has(Input::Key { scancode: 0x48, extended: true, down: true }) && has(Input::Key { scancode: 0x48, extended: true, down: false }), "{all:?}");
    assert!(all.iter().any(|i| matches!(i, Input::MouseMove { x, y } if x.abs_diff(32768) < 200 && y.abs_diff(32768) < 200)), "{all:?}");
    assert!(clicks.try_iter().any(|c| matches!(c, Click::Front(true))));

    // Layar penuh lewat tombolnya, lalu Putuskan: keduanya di kanan bilah.
    let full = to(g.width as i16 - 160, -20);
    i.apply(spot(r, full));
    for down in [true, false] { i.apply(Input::MouseButton { button: Button::Left, down }); }
    until("layar penuh", || { let g = c.get_geometry(id).unwrap().reply().unwrap(); g.width as i32 == r.right - r.left });
    until("bilahnya sembunyi sendiri", || { i.apply(spot(r, (mid.0, mid.1))); c.get_geometry(id).unwrap().reply().unwrap().height as i32 == r.bottom - r.top });
    until("digambar ulang", || show.stale());
    w.close();
    ui.join().unwrap();
    assert!(heard.try_iter().count() < 10_000 && heard.recv().is_err(), "pengirim input harus dilepas supaya sesinya berakhir");
}
