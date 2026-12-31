//! Menjalankan input viewer di Mac lewat CGEvent.
use crate::gpu::RECT;
use crate::keys::mac_key;
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGEventType, CGMouseButton, CGScrollEventUnit};
use rf_proto::msg::{Button, Input};
use std::time::{Duration, Instant};

/// Jeda dan jarak dua klik yang masih dihitung klik ganda. Di Mac pengirimnya yang menghitung.
const AGAIN: Duration = Duration::from_millis(500);
const NEAR: f64 = 4.0;
/// Titik per satuan roda Windows: 80 per takik, dan guliran dari HP kira-kira mengikuti jari.
const WHEEL: f64 = 2.0 / 3.0;
const CAPS: u16 = 57;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held { Key(u16), Mouse(Button) }

/// Tombol yang masih ditahan dilepas saat drop, supaya koneksi putus tidak
/// meninggalkan Command atau mouse tersangkut.
pub struct Injector { screen: RECT, at: CGPoint, held: Vec<Held>, caps: bool, wheel: (f64, f64), clicked: Option<(Instant, CGPoint, Button, i64)> }

impl Injector {
    pub fn new(screen: RECT) -> Self { Self { screen, at: CGPoint::new(screen.left as f64, screen.top as f64), held: vec![], caps: false, wheel: (0.0, 0.0), clicked: None } }

    pub fn set_screen(&mut self, screen: RECT) { self.screen = screen; }

    pub fn apply(&mut self, input: Input) {
        match input {
            Input::MouseMove { x, y } => {
                self.at = spot(self.screen, x, y);
                let held = self.held.iter().find_map(|h| if let Held::Mouse(b) = h { Some(*b) } else { None });
                self.mouse(held.map_or(CGEventType::MouseMoved, |b| kinds(b)[2]), held.unwrap_or(Button::Left), 0);
            }
            Input::MouseButton { button, down } => {
                if down { self.clicked = Some((Instant::now(), self.at, button, self.count(button))); }
                self.track(Held::Mouse(button), down);
                self.press(button, down);
            }
            Input::Wheel { dx, dy } => {
                // Arah mendatar Windows berlawanan dengan Mac.
                self.wheel = (self.wheel.0 - dx as f64 * WHEEL, self.wheel.1 + dy as f64 * WHEEL);
                let (x, y) = (self.wheel.0.trunc(), self.wheel.1.trunc());
                self.wheel = (self.wheel.0 - x, self.wheel.1 - y);
                if x != 0.0 || y != 0.0 { self.post(CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, y as i32, x as i32, 0).as_deref()); }
            }
            Input::Key { scancode, extended, down } => if let Some(k) = mac_key(scancode, extended) {
                if k == CAPS && down { self.caps = !self.caps; }
                let again = down && self.held.contains(&Held::Key(k));
                self.track(Held::Key(k), down);
                self.key(k, down, again);
            },
            Input::Text(c) => text(c),
            // Dikerjakan host sendiri, bukan sebagai input.
            Input::Dark(_) => {}
            Input::ReleaseAll => self.release_all(),
        }
    }

    fn track(&mut self, h: Held, down: bool) { self.held.retain(|o| *o != h); if down { self.held.push(h); } }

    fn release_all(&mut self) {
        while let Some(h) = self.held.pop() {
            match h { Held::Key(k) => self.key(k, false, false), Held::Mouse(b) => self.press(b, false) }
        }
    }

    /// Klik keberapa ini di tempat yang sama.
    fn count(&self, b: Button) -> i64 {
        match self.clicked { Some((t, p, o, n)) if o == b && t.elapsed() < AGAIN && (p.x - self.at.x).hypot(p.y - self.at.y) <= NEAR => n + 1, _ => 1 }
    }

    fn press(&self, b: Button, down: bool) { self.mouse(kinds(b)[!down as usize], b, self.clicked.filter(|c| c.2 == b).map_or(1, |c| c.3)); }

    fn mouse(&self, kind: CGEventType, b: Button, clicks: i64) {
        let e = CGEvent::new_mouse_event(None, kind, self.at, CGMouseButton(number(b)));
        CGEvent::set_integer_value_field(e.as_deref(), CGEventField::MouseEventButtonNumber, number(b) as i64);
        if clicks > 0 { CGEvent::set_integer_value_field(e.as_deref(), CGEventField::MouseEventClickState, clicks); }
        self.post(e.as_deref());
    }

    fn key(&self, code: u16, down: bool, again: bool) {
        let e = CGEvent::new_keyboard_event(None, code, down);
        if again { CGEvent::set_integer_value_field(e.as_deref(), CGEventField::KeyboardEventAutorepeat, 1); }
        self.post(e.as_deref());
    }

    /// Penandanya disusun sendiri: macOS baru mencatat Command yang ditekan
    /// sesaat kemudian, sehingga Cmd+C yang cepat bisa menjadi C saja.
    fn post(&self, e: Option<&CGEvent>) {
        let all = CGEventFlags::MaskShift | CGEventFlags::MaskControl | CGEventFlags::MaskAlternate | CGEventFlags::MaskCommand | CGEventFlags::MaskAlphaShift;
        let mut f = CGEvent::flags(e) & !all;
        for h in &self.held { if let Held::Key(k) = h { f |= flag(*k); } }
        if self.caps { f |= CGEventFlags::MaskAlphaShift; }
        CGEvent::set_flags(e, f);
        CGEvent::post(CGEventTapLocation::HIDEventTap, e);
    }
}

impl Drop for Injector { fn drop(&mut self) { self.release_all(); } }

/// Keadaan input macOS yang sebenarnya, untuk membuktikan injeksi sampai.
pub fn cursor() -> (i32, i32) { let p = CGEvent::location(CGEvent::new(None).as_deref()); (p.x as i32, p.y as i32) }
pub fn is_down(code: u16) -> bool { CGEventSource::key_state(CGEventSourceStateID::CombinedSessionState, code) }

fn flag(code: u16) -> CGEventFlags {
    match code { 56 | 60 => CGEventFlags::MaskShift, 59 | 62 => CGEventFlags::MaskControl, 58 | 61 => CGEventFlags::MaskAlternate, 54 | 55 => CGEventFlags::MaskCommand, _ => CGEventFlags::empty() }
}

fn spot(r: RECT, x: u16, y: u16) -> CGPoint {
    let at = |v: u16, lo: i32, hi: i32| lo as f64 + v as f64 * (hi - lo - 1).max(0) as f64 / 65535.0;
    CGPoint::new(at(x, r.left, r.right), at(y, r.top, r.bottom))
}

fn number(b: Button) -> u32 { match b { Button::Left => 0, Button::Right => 1, Button::Middle => 2, Button::X1 => 3, Button::X2 => 4 } }

/// Ditekan, dilepas, dan digeser sambil ditekan.
fn kinds(b: Button) -> [CGEventType; 3] {
    match b {
        Button::Left => [CGEventType::LeftMouseDown, CGEventType::LeftMouseUp, CGEventType::LeftMouseDragged],
        Button::Right => [CGEventType::RightMouseDown, CGEventType::RightMouseUp, CGEventType::RightMouseDragged],
        _ => [CGEventType::OtherMouseDown, CGEventType::OtherMouseUp, CGEventType::OtherMouseDragged],
    }
}

/// Satu huruf, tanpa bergantung pada tata letak keyboard.
fn text(c: char) {
    if c.is_control() { return; }
    let (mut b, units) = ([0; 2], c.len_utf16());
    c.encode_utf16(&mut b);
    for down in [true, false] {
        let e = CGEvent::new_keyboard_event(None, 0, down);
        // SAFETY: `b` hidup selama pemanggilan dan berisi `units` satuan.
        unsafe { CGEvent::keyboard_set_unicode_string(e.as_deref(), units as _, b.as_ptr()) };
        CGEvent::set_flags(e.as_deref(), CGEventFlags::empty());
        CGEvent::post(CGEventTapLocation::HIDEventTap, e.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_lands_on_the_right_display() {
        let left = RECT { left: -1920, top: 100, right: 0, bottom: 1180 };
        let p = |x, y| { let p = spot(left, x, y); (p.x, p.y) };
        assert_eq!((p(0, 0), p(65535, 65535)), ((-1920.0, 100.0), (-1.0, 1179.0)));
    }

    #[test]
    fn quick_clicks_in_one_place_are_counted() {
        let mut i = Injector::new(RECT { left: 0, top: 0, right: 1000, bottom: 1000 });
        assert_eq!(i.count(Button::Left), 1);
        i.clicked = Some((Instant::now(), i.at, Button::Left, 1));
        assert_eq!((i.count(Button::Left), i.count(Button::Right)), (2, 1));
        i.at.x += 50.0;
        assert_eq!(i.count(Button::Left), 1);
    }
}
