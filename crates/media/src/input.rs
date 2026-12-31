use rf_proto::msg::{Button, Input};
use std::collections::HashSet;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Menjalankan input viewer di host. Tombol yang masih ditahan dilepas saat
/// drop, supaya koneksi putus tidak meninggalkan Ctrl atau mouse tersangkut.
pub struct Injector { screen: RECT, held: HashSet<Held> }

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Held { Key(u16, bool), Mouse(u8) }

const BUTTONS: [Button; 5] = [Button::Left, Button::Right, Button::Middle, Button::X1, Button::X2];

impl Injector {
    pub fn new(screen: RECT) -> Self { Self { screen, held: HashSet::new() } }

    pub fn set_screen(&mut self, screen: RECT) { self.screen = screen; }

    pub fn apply(&mut self, input: Input) {
        match input {
            Input::MouseMove { x, y } => {
                let v = unsafe {
                    [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|m| GetSystemMetrics(m))
                };
                let dx = to_virtual(x, self.screen.left, self.screen.right, v[0], v[2]);
                let dy = to_virtual(y, self.screen.top, self.screen.bottom, v[1], v[3]);
                mouse(dx, dy, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK);
            }
            Input::MouseButton { button, down } => {
                self.track(Held::Mouse(BUTTONS.iter().position(|b| *b == button).unwrap_or(0) as u8), down);
                press(button, down);
            }
            Input::Wheel { dx, dy } => {
                if dy != 0 { mouse(0, 0, dy as i32, MOUSEEVENTF_WHEEL); }
                if dx != 0 { mouse(0, 0, dx as i32, MOUSEEVENTF_HWHEEL); }
            }
            Input::Key { scancode, extended, down } => {
                self.track(Held::Key(scancode, extended), down);
                key(scancode, extended, down);
            }
            Input::ReleaseAll => self.release_all(),
            Input::Text(c) => text(c),
            // Dikerjakan host sendiri, bukan sebagai input.
            Input::Dark(_) => {}
        }
    }

    fn track(&mut self, h: Held, down: bool) { if down { self.held.insert(h); } else { self.held.remove(&h); } }

    fn release_all(&mut self) {
        for h in self.held.drain() {
            match h {
                Held::Key(s, e) => key(s, e, false),
                Held::Mouse(i) => press(BUTTONS[i as usize], false),
            }
        }
    }
}

impl Drop for Injector { fn drop(&mut self) { self.release_all(); } }

/// Keadaan input Windows yang sebenarnya, untuk membuktikan injeksi sampai.
pub fn cursor() -> (i32, i32) {
    let mut p = windows::Win32::Foundation::POINT::default();
    unsafe { let _ = GetCursorPos(&mut p); }
    (p.x, p.y)
}

pub fn is_down(vk: u16) -> bool { unsafe { GetAsyncKeyState(vk as i32) < 0 } }

/// Posisi relatif monitor menjadi koordinat 0..=65535 desktop virtual.
fn to_virtual(pos: u16, lo: i32, hi: i32, vlo: i32, vlen: i32) -> i32 {
    let px = lo as i64 + (pos as i64 * (hi - lo - 1).max(0) as i64 + 32767) / 65535;
    let span = (vlen as i64 - 1).max(1);
    (((px - vlo as i64) * 65535 + span / 2) / span) as i32
}

fn press(b: Button, down: bool) {
    let (d, u, data) = match b {
        Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        Button::X1 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
        Button::X2 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
    };
    mouse(0, 0, data, if down { d } else { u });
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) {
    send(INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } } });
}

fn key(scan: u16, extended: bool, down: bool) {
    let mut flags = KEYEVENTF_SCANCODE;
    if extended { flags |= KEYEVENTF_EXTENDEDKEY; }
    if !down { flags |= KEYEVENTF_KEYUP; }
    send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } });
}

/// Satu huruf, tanpa bergantung pada tata letak keyboard.
fn text(c: char) {
    if c.is_control() { return; }
    // Emoji terdiri dari dua bagian, dan Windows menyatukannya lagi.
    for unit in c.encode_utf16(&mut [0; 2]) {
        for up in [KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP] {
            send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: *unit, dwFlags: KEYEVENTF_UNICODE | up, time: 0, dwExtraInfo: 0 } } });
        }
    }
}

fn send(i: INPUT) {
    // Nol berarti ditolak Windows, misalnya karena jendela aktif berjalan sebagai admin.
    if unsafe { SendInput(&[i], size_of::<INPUT>() as i32) } == 0 {
        tracing::debug!("input ditolak Windows: {}", windows::core::Error::from_thread());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_monitor_edges_into_virtual_desktop() {
        assert_eq!((to_virtual(0, 0, 1920, 0, 1920), to_virtual(65535, 0, 1920, 0, 1920)), (0, 65535));
        // Monitor kedua di kanan monitor utama.
        assert_eq!(to_virtual(65535, 1920, 3840, 0, 3840), 65535);
        assert!((32767..=32785).contains(&to_virtual(0, 1920, 3840, 0, 3840)));
        // Monitor kedua di kiri, dengan koordinat negatif.
        assert_eq!(to_virtual(0, -1920, 0, -1920, 3840), 0);
    }
}
