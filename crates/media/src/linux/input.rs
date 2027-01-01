//! Menjalankan input viewer: di X11 lewat XTEST, di Wayland lewat portal desktopnya.
use crate::gpu::RECT;
use crate::keys::linux_key;
use crate::portal::{self, Act};
use anyhow::{Context, Result};
use rf_proto::msg::{Button, Input};
use std::collections::VecDeque;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Satu takik roda Windows.
const NOTCH: i32 = 120;
const SHIFT: u8 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held { Key(u8), Mouse(u8) }

/// Tombol yang masih ditahan dilepas saat drop, supaya koneksi putus tidak
/// meninggalkan Ctrl atau mouse tersangkut.
pub struct Injector { x: Option<(RustConnection, Window)>, screen: RECT, held: Vec<Held>, wheel: (i32, i32), letters: Letters }

fn open() -> Result<(RustConnection, Window)> {
    let (c, s) = crate::x11::connect()?;
    c.xtest_get_version(2, 2)?.reply().context("server X tanpa XTEST")?;
    Ok((c, s.root))
}

impl Injector {
    pub fn new(screen: RECT) -> Self {
        // Di Wayland sesinya dicari saat dipakai, karena bisa berganti di tengah jalan.
        let x = if portal::wayland() { None } else { open().inspect_err(|e| tracing::warn!("input: {e:#}")).ok() };
        Self { x, screen, held: vec![], wheel: (0, 0), letters: Letters::default() }
    }

    pub fn set_screen(&mut self, screen: RECT) { self.screen = screen; }

    pub fn apply(&mut self, input: Input) {
        match input {
            Input::MouseMove { x, y } if portal::wayland() => if let Some(p) = portal::live() {
                p.act(Act::Point((x as f64 / 65535.0, y as f64 / 65535.0), (self.screen.right - self.screen.left, self.screen.bottom - self.screen.top)));
            },
            Input::MouseMove { x, y } => {
                let (x, y) = spot(self.screen, x, y);
                self.send(MOTION_NOTIFY_EVENT, 0, x, y);
            }
            Input::MouseButton { button, down } => self.press(Held::Mouse(match button { Button::Left => 1, Button::Middle => 2, Button::Right => 3, Button::X1 => 8, Button::X2 => 9 }), down),
            Input::Wheel { dx, dy } => {
                self.wheel = (self.wheel.0 + dx as i32, self.wheel.1 + dy as i32);
                let (x, y) = (self.wheel.0 / NOTCH, self.wheel.1 / NOTCH);
                self.wheel = (self.wheel.0 % NOTCH, self.wheel.1 % NOTCH);
                // X11 mengenal roda sebagai tombol: atas, bawah, kiri, kanan.
                for (n, up, down) in [(y, 4, 5), (x, 7, 6)] {
                    for _ in 0..n.abs().min(50) { let b = if n > 0 { up } else { down }; self.raw(Held::Mouse(b), true); self.raw(Held::Mouse(b), false); }
                }
            }
            Input::Key { scancode, extended, down } => if let Some(k) = linux_key(scancode, extended) { self.press(Held::Key(k as u8 + 8), down); },
            Input::Text(c) if portal::wayland() => if let Some(p) = portal::live().filter(|_| !c.is_control()) { p.act(Act::Letter(keysym(c) as i32)); },
            Input::Text(c) => if let Some((x, root)) = self.x.as_ref().filter(|_| !c.is_control()) {
                if let Err(e) = self.letters.write(x, *root, c) { tracing::debug!("huruf: {e:#}"); }
            },
            // Dikerjakan host sendiri, bukan sebagai input.
            Input::Dark(_) => {}
            Input::ReleaseAll => while let Some(h) = self.held.pop() { self.raw(h, false); },
        }
        if let Some((x, _)) = &self.x { let _ = x.flush(); }
    }

    fn press(&mut self, h: Held, down: bool) {
        let was = self.held.contains(&h);
        // Server X atau desktopnya sendiri yang mengulang tombol yang ditahan.
        if down && was { return; }
        if down { self.held.push(h); } else { self.held.retain(|o| *o != h); }
        self.raw(h, down);
    }

    fn raw(&self, h: Held, down: bool) {
        if portal::wayland() {
            let Some(p) = portal::live() else { return };
            match h {
                Held::Key(k) => p.act(Act::Key(k as i32 - 8, down)),
                // Satu takik roda hanya dikirim sekali, bukan ditekan lalu dilepas.
                Held::Mouse(b @ 4..=7) => if down { p.act(Act::Wheel(b > 5, if b % 2 == 0 { -1 } else { 1 })); },
                Held::Mouse(b) => p.act(Act::Button(match b { 1 => 0x110, 2 => 0x112, 3 => 0x111, 8 => 0x113, _ => 0x114 }, down)),
            }
            return;
        }
        let (kind, n) = match (h, down) {
            (Held::Key(k), true) => (KEY_PRESS_EVENT, k), (Held::Key(k), false) => (KEY_RELEASE_EVENT, k),
            (Held::Mouse(b), true) => (BUTTON_PRESS_EVENT, b), (Held::Mouse(b), false) => (BUTTON_RELEASE_EVENT, b),
        };
        self.send(kind, n, 0, 0);
    }

    fn send(&self, kind: u8, detail: u8, x: i16, y: i16) { if let Some((c, root)) = &self.x { let _ = c.xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, *root, x, y, 0); } }
}

impl Drop for Injector {
    fn drop(&mut self) {
        self.apply(Input::ReleaseAll);
        if let Some((x, _)) = &self.x { self.letters.forget(x); let _ = x.sync(); }
    }
}

/// Huruf dari keyboard layar, yang tidak bergantung pada tata letak keyboard di sini.
/// Yang tidak ada di tata letaknya dipinjamkan tombol yang tidak dipakai.
#[derive(Default)]
struct Letters { spare: Vec<u8>, lent: VecDeque<(u32, u8)>, looked: bool }

impl Letters {
    fn write(&mut self, c: &RustConnection, root: Window, letter: char) -> Result<()> {
        let (lo, hi) = (c.setup().min_keycode, c.setup().max_keycode);
        let map = c.get_keyboard_mapping(lo, hi - lo + 1)?.reply()?;
        let per = (map.keysyms_per_keycode as usize).max(1);
        let want = keysym(letter);
        let keys = || map.keysyms.chunks_exact(per).enumerate().map(|(n, k)| (n as u8 + lo, k));
        if !std::mem::replace(&mut self.looked, true) { self.spare = keys().filter(|(_, k)| k.iter().all(|s| *s == 0)).map(|(n, _)| n).take(24).collect(); }
        let tap = |code: u8, shift: bool| -> Result<()> {
            let send = |kind, code| c.xtest_fake_input(kind, code, x11rb::CURRENT_TIME, root, 0, 0, 0).map(|_| ());
            if shift { send(KEY_PRESS_EVENT, SHIFT)?; }
            send(KEY_PRESS_EVENT, code)?;
            send(KEY_RELEASE_EVENT, code)?;
            if shift { send(KEY_RELEASE_EVENT, SHIFT)?; }
            Ok(())
        };
        // Tata letak kedua atau Caps Lock mengubah arti tombolnya, jadi jalan pintas ini tidak dipakai.
        let plain = u16::from(c.query_pointer(root)?.reply()?.mask) & 0x6002 == 0;
        if let Some((code, k)) = keys().find(|(n, k)| plain && !self.spare.contains(n) && k.iter().take(2).any(|s| *s == want)) { return tap(code, k[0] != want); }
        if let Some((_, code)) = self.lent.iter().find(|l| l.0 == want) { return tap(*code, false); }
        let code = match self.spare.len() > self.lent.len() { true => self.spare[self.lent.len()], false => self.lent.pop_front().context("tidak ada tombol kosong")?.1 };
        c.change_keyboard_mapping(1, code, 2, &[want, want])?;
        c.sync()?;
        // Aplikasi yang sedang dipakai perlu waktu untuk membaca tata letak barunya.
        std::thread::sleep(Duration::from_millis(20));
        self.lent.push_back((want, code));
        tap(code, false)
    }

    fn forget(&mut self, c: &RustConnection) {
        if self.lent.is_empty() { return; }
        // Huruf terakhir harus sudah dibaca sebelum tombolnya dikosongkan.
        std::thread::sleep(Duration::from_millis(50));
        for (_, code) in self.lent.drain(..) { let _ = c.change_keyboard_mapping(1, code, 1, &[0]); }
    }
}

fn keysym(c: char) -> u32 { match c as u32 { n @ (0x20..=0x7e | 0xa0..=0xff) => n, n => 0x0100_0000 | n } }

fn spot(r: RECT, x: u16, y: u16) -> (i16, i16) {
    let at = |v: u16, lo: i32, hi: i32| (lo as i64 + (v as i64 * (hi - lo - 1).max(0) as i64 + 32767) / 65535) as i16;
    (at(x, r.left, r.right), at(y, r.top, r.bottom))
}

/// Keadaan input X11 yang sebenarnya, untuk membuktikan injeksi sampai.
pub fn cursor() -> (i32, i32) {
    let ask = || -> Result<(i32, i32)> { let (c, s) = crate::x11::connect()?; let p = c.query_pointer(s.root)?.reply()?; Ok((p.root_x as i32, p.root_y as i32)) };
    ask().unwrap_or_default()
}

pub fn is_down(code: u16) -> bool {
    let ask = || -> Result<bool> { Ok(crate::x11::connect()?.0.query_keymap()?.reply()?.keys[code as usize / 8] >> (code % 8) & 1 == 1) };
    ask().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_lands_on_the_right_monitor() {
        let right = RECT { left: 1920, top: 100, right: 3840, bottom: 1180 };
        assert_eq!((spot(right, 0, 0), spot(right, 65535, 65535)), ((1920, 100), (3839, 1179)));
    }

    #[test]
    fn letters_have_their_own_keysyms() { assert_eq!(['a', 'é', 'Ω', '😀'].map(keysym), [0x61, 0xe9, 0x0100_03a9, 0x0101_f600]); }
}
