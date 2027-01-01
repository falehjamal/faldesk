//! Keyboard dan roda mouse Mac, serta huruf dari keyboard layar, menjadi input
//! Windows. Logika murni, jadi bisa diuji di sistem mana pun.
use rf_proto::msg::Input;

/// Command kiri menjadi Ctrl supaya Cmd+C, Cmd+V, dan kawan-kawan langsung
/// bekerja di Windows. Command kanan menjadi tombol Windows.
const CMD_LEFT: u16 = 55;
const CMD_RIGHT: u16 = 54;
const CONTROL_LEFT: u16 = 59;
const CAPS: u16 = 57;
/// Bit Command di `NSEventModifierFlags`.
pub const COMMAND: usize = 1 << 20;
pub const CONTROL: usize = 1 << 18;

/// Kode tombol Mac menjadi scancode dan penanda extended Windows.
pub fn scancode(mac: u16) -> Option<(u16, bool)> {
    // Urut dari kode 0; 0 berarti tidak ada padanannya.
    const PLAIN: [u8; 54] = [
        0x1E, 0x1F, 0x20, 0x21, 0x23, 0x22, 0x2C, 0x2D, 0x2E, 0x2F, 0x56, 0x30, 0x10, 0x11, 0x12, 0x13, 0x15, 0x14, 0x02, 0x03, 0x04, 0x05, 0x07, 0x06, 0x0D, 0x0A, 0x08,
        0x0C, 0x09, 0x0B, 0x1B, 0x18, 0x16, 0x1A, 0x17, 0x19, 0x1C, 0x26, 0x24, 0x28, 0x25, 0x27, 0x2B, 0x33, 0x35, 0x31, 0x32, 0x34, 0x0F, 0x39, 0x29, 0x0E, 0, 0x01,
    ];
    if let Some(s) = PLAIN.get(mac as usize) { return (*s != 0).then_some((*s as u16, false)); }
    Some(match mac {
        CMD_RIGHT => (0x5B, true), CMD_LEFT => (0x1D, false),
        56 => (0x2A, false), CAPS => (0x3A, false), 58 => (0x38, false), 59 => (0x1D, false), 60 => (0x36, false), 61 => (0x38, true), 62 => (0x1D, true),
        // Angka di kanan.
        65 => (0x53, false), 67 => (0x37, false), 69 => (0x4E, false), 71 => (0x45, false), 75 => (0x35, true), 76 => (0x1C, true), 78 => (0x4A, false), 81 => (0x59, false),
        82 => (0x52, false), 83 => (0x4F, false), 84 => (0x50, false), 85 => (0x51, false), 86 => (0x4B, false), 87 => (0x4C, false), 88 => (0x4D, false), 89 => (0x47, false), 91 => (0x48, false), 92 => (0x49, false),
        // F1 sampai F20; F13 dan F14 menempati PrintScreen dan ScrollLock.
        122 => (0x3B, false), 120 => (0x3C, false), 99 => (0x3D, false), 118 => (0x3E, false), 96 => (0x3F, false), 97 => (0x40, false), 98 => (0x41, false), 100 => (0x42, false),
        101 => (0x43, false), 109 => (0x44, false), 103 => (0x57, false), 111 => (0x58, false), 105 => (0x37, true), 107 => (0x46, false), 106 => (0x67, false), 64 => (0x68, false),
        79 => (0x69, false), 80 => (0x6A, false), 90 => (0x6B, false),
        114 => (0x52, true), 115 => (0x47, true), 116 => (0x49, true), 117 => (0x53, true), 119 => (0x4F, true), 121 => (0x51, true),
        123 => (0x4B, true), 124 => (0x4D, true), 125 => (0x50, true), 126 => (0x48, true),
        _ => return None,
    })
}

/// Kebalikannya, untuk Mac yang dikendalikan. Ctrl kiri menjadi Command, supaya
/// Ctrl+C dan kawan-kawan dari Windows langsung bekerja. Control yang sebenarnya
/// ada di Ctrl kanan dan tombol Windows.
pub fn mac_key(scan: u16, extended: bool) -> Option<u16> {
    match (scan, extended) {
        (0x1D, false) => Some(CMD_LEFT),
        (0x5B | 0x5C, true) => Some(CONTROL_LEFT),
        k => (0..128).find(|m| scancode(*m) == Some(k)),
    }
}

/// Scancode Windows menjadi kode tombol Linux (`input-event-codes.h`). Keduanya berasal
/// dari keyboard PC yang sama, jadi sebagian besar nomornya sama.
pub fn linux_key(scan: u16, extended: bool) -> Option<u16> {
    Some(match (scan, extended) {
        (0x45, _) => 69,
        (1..=0x53 | 0x56..=0x58, false) => scan,
        (0x64..=0x6E, false) => scan - 0x64 + 183,
        (0x76, false) => 194,
        // Tombol keyboard Jepang dan Brasil.
        (0x70, false) => 93, (0x73, false) => 89, (0x79, false) => 92, (0x7B, false) => 94, (0x7D, false) => 124, (0x7E, false) => 121,
        (s, true) => *LINUX_EXTENDED.iter().find(|(w, _)| *w == s).map(|(_, l)| l)?,
        _ => return None,
    })
}

const LINUX_EXTENDED: [(u16, u16); 26] = [
    (0x1C, 96), (0x1D, 97), (0x35, 98), (0x37, 99), (0x38, 100), (0x47, 102), (0x48, 103), (0x49, 104), (0x4B, 105), (0x4D, 106), (0x4F, 107),
    (0x50, 108), (0x51, 109), (0x52, 110), (0x53, 111), (0x5B, 125), (0x5C, 126), (0x5D, 127),
    (0x20, 113), (0x2E, 114), (0x30, 115), (0x19, 163), (0x22, 164), (0x10, 165), (0x24, 166), (0x32, 172),
];

/// Kebalikannya, untuk Linux yang mengendalikan.
pub fn from_linux(code: u16) -> Option<(u16, bool)> {
    LINUX_EXTENDED.iter().find(|(_, l)| *l == code).map(|(w, _)| (*w, true)).or_else(|| (1..0x80).find(|s| linux_key(*s, false) == Some(code)).map(|s| (s, false)))
}

fn key(mac: u16, down: bool) -> Option<Input> { scancode(mac).map(|(scancode, extended)| Input::Key { scancode, extended, down }) }

/// Bit khusus perangkat di `modifierFlags`, yang membedakan kiri dan kanan.
fn modifier_bit(mac: u16) -> Option<usize> {
    Some(match mac { 59 => 0x1, 56 => 0x2, 60 => 0x4, CMD_LEFT => 0x8, CMD_RIGHT => 0x10, 58 => 0x20, 61 => 0x40, 62 => 0x2000, _ => return None })
}

/// macOS tidak mengirim "tombol dilepas" untuk tombol yang ditekan bersama
/// Command. Yang ditekan begitu dicatat, dan dilepas saat Command dilepas.
#[derive(Default)]
pub struct Keyboard { with_command: Vec<u16> }

impl Keyboard {
    pub fn press(&mut self, mac: u16, down: bool, flags: usize) -> Option<Input> {
        self.with_command.retain(|k| *k != mac);
        if down && flags & COMMAND != 0 { self.with_command.push(mac); }
        key(mac, down)
    }

    pub fn modifiers(&mut self, mac: u16, flags: usize) -> Vec<Input> {
        // Caps Lock hanya dilaporkan sekali tiap ditekan.
        if mac == CAPS { return [key(CAPS, true), key(CAPS, false)].into_iter().flatten().collect(); }
        let Some(bit) = modifier_bit(mac) else { return vec![] };
        let mut out = vec![];
        if flags & COMMAND == 0 { out.extend(self.with_command.drain(..).filter_map(|k| key(k, false))); }
        out.extend(key(mac, flags & bit != 0));
        out
    }

    pub fn clear(&mut self) { self.with_command.clear(); }
}

/// Mengumpulkan geseran halus trackpad menjadi satuan roda Windows, 120 per takik.
#[derive(Default)]
pub struct Wheel { x: f64, y: f64 }

impl Wheel {
    /// `precise`: trackpad atau Magic Mouse, dalam poin; selain itu dalam baris.
    pub fn turn(&mut self, dx: f64, dy: f64, precise: bool) -> Option<Input> {
        let unit = if precise { 3.0 } else { 120.0 };
        // Arah mendatar Windows berlawanan dengan Mac.
        (self.x, self.y) = (self.x - dx * unit, self.y + dy * unit);
        let (x, y) = (self.x.trunc().clamp(-32000.0, 32000.0), self.y.trunc().clamp(-32000.0, 32000.0));
        if x == 0.0 && y == 0.0 { return None; }
        (self.x, self.y) = (self.x - x, self.y - y);
        Some(Input::Wheel { dx: x as i16, dy: y as i16 })
    }
}

const SHIFT_RIGHT: u16 = 0x36;

/// Tombol yang menghasilkan huruf ini di keyboard AS, dan apakah perlu Shift.
fn us_key(c: char) -> Option<(u16, bool)> {
    const ROWS: [(u16, &str, &str); 4] = [(0x02, "1234567890-=", "!@#$%^&*()_+"), (0x10, "qwertyuiop[]", "QWERTYUIOP{}"), (0x1E, "asdfghjkl;'`", "ASDFGHJKL:\"~"), (0x2B, "\\zxcvbnm,./", "|ZXCVBNM<>?")];
    if c == ' ' { return Some((0x39, false)); }
    ROWS.iter().find_map(|(first, plain, shifted)| [(plain, false), (shifted, true)].into_iter().find_map(|(row, shift)| row.chars().position(|r| r == c).map(|i| (first + i as u16, shift))))
}

/// Satu huruf dari keyboard layar. `held`: Ctrl, Alt, atau sejenisnya sedang
/// ditahan, jadi yang dibutuhkan tombolnya, bukan hurufnya. `text`: host
/// mengenal `Input::Text`. Kosong bila host lama tidak punya cara mengetiknya.
pub fn typed(c: char, held: bool, text: bool) -> Vec<Input> {
    let press = |scancode| [true, false].map(|down| Input::Key { scancode, extended: false, down });
    match c {
        '\n' => return press(0x1C).into(),
        '\t' => return press(0x0F).into(),
        '\u{8}' => return press(0x0E).into(),
        _ if text && !held => return vec![Input::Text(c)],
        _ => {}
    }
    // Keyboard HP suka mulai dengan huruf besar; Ctrl+C tidak boleh jadi Ctrl+Shift+C.
    let c = if held { c.to_ascii_lowercase() } else { c };
    match us_key(c) {
        Some((s, false)) => press(s).into(),
        // Shift kanan, supaya Shift kiri yang sedang ditahan tidak ikut lepas.
        Some((s, true)) => { let [down, up] = press(SHIFT_RIGHT); let [a, b] = press(s); vec![down, a, b, up] }
        None if text => vec![Input::Text(c)],
        None => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_linux_key_comes_back_as_the_same_scancode() {
        let all = (1..0x80).map(|s| (s, false)).chain(LINUX_EXTENDED.map(|(s, _)| (s, true)));
        let mut seen = std::collections::HashSet::new();
        for (s, e) in all {
            let Some(k) = linux_key(s, e) else { continue };
            assert!(seen.insert(k), "{k} dipakai dua kali");
            assert_eq!(from_linux(k), Some((s, e)));
        }
        // A, panah atas, Ctrl kanan, F12, dan F24.
        assert_eq!([(0x1E, false), (0x48, true), (0x1D, true), (0x58, false), (0x76, false)].map(|(s, e)| linux_key(s, e)), [30, 103, 97, 88, 194].map(Some));
        assert_eq!((linux_key(0x54, false), linux_key(0x01, true), from_linux(240)), (None, None, None));
    }
    use std::collections::HashSet;

    const DOWN: fn(u16, bool) -> Input = |scancode, extended| Input::Key { scancode, extended, down: true };
    const UP: fn(u16, bool) -> Input = |scancode, extended| Input::Key { scancode, extended, down: false };

    #[test]
    fn letters_digits_and_arrows_land_on_the_right_windows_keys() {
        // Kode Mac untuk QWERTY, 1-0, dan panah, dibandingkan scancode set 1.
        for (mac, win) in [12, 13, 14, 15, 17, 16, 32, 34, 31, 35].into_iter().zip(0x10..) { assert_eq!(scancode(mac), Some((win, false)), "{mac}"); }
        for (mac, win) in [0, 1, 2, 3, 5, 4, 38, 40, 37].into_iter().zip(0x1E..) { assert_eq!(scancode(mac), Some((win, false)), "{mac}"); }
        for (mac, win) in [6, 7, 8, 9, 11, 45, 46].into_iter().zip(0x2C..) { assert_eq!(scancode(mac), Some((win, false)), "{mac}"); }
        for (mac, win) in [18, 19, 20, 21, 23, 22, 26, 28, 25, 29].into_iter().zip(0x02..) { assert_eq!(scancode(mac), Some((win, false)), "{mac}"); }
        assert_eq!([126, 125, 123, 124].map(scancode), [(0x48, true), (0x50, true), (0x4B, true), (0x4D, true)].map(Some));
        assert_eq!([36, 48, 49, 51, 53].map(scancode), [0x1C, 0x0F, 0x39, 0x0E, 0x01].map(|s| Some((s, false))));
    }

    #[test]
    fn no_two_keys_collide_except_command_and_control() {
        let mut seen = HashSet::new();
        for mac in 0..128 { if let Some(s) = scancode(mac) { assert!(seen.insert(s) || mac == 59, "tombol {mac} bentrok di {s:x?}"); } }
        assert!(seen.len() > 95, "{}", seen.len());
    }

    #[test]
    fn every_key_comes_back_from_windows_to_the_same_mac_key() {
        for mac in 0..128 {
            let Some((s, e)) = scancode(mac) else { continue };
            // Command kanan dikirim sebagai tombol Windows, dan Control kiri sebagai Ctrl.
            let want = match mac { CMD_RIGHT => CONTROL_LEFT, CONTROL_LEFT => CMD_LEFT, m => m };
            assert_eq!(mac_key(s, e), Some(want), "tombol {mac}");
        }
        assert_eq!([mac_key(0x2E, false), mac_key(0x1D, true), mac_key(0x7F, true)], [Some(8), Some(62), None]);
    }

    #[test]
    fn command_c_becomes_control_c_and_nothing_sticks() {
        let mut k = Keyboard::default();
        assert_eq!(k.modifiers(CMD_LEFT, COMMAND | 0x8), [DOWN(0x1D, false)]);
        assert_eq!(k.press(8, true, COMMAND | 0x8), Some(DOWN(0x2E, false)));
        // macOS tidak pernah mengirim pelepasan C.
        assert_eq!(k.modifiers(CMD_LEFT, 0), [UP(0x2E, false), UP(0x1D, false)]);
        assert_eq!(k.press(8, true, 0), Some(DOWN(0x2E, false)));
        assert_eq!(k.modifiers(56, 0x2), [DOWN(0x2A, false)]);
        assert_eq!(k.modifiers(CAPS, 0), [DOWN(0x3A, false), UP(0x3A, false)]);
    }

    #[test]
    fn typed_letters_use_text_when_possible_and_keys_when_needed() {
        assert_eq!(typed('é', false, true), [Input::Text('é')]);
        assert_eq!(typed('é', false, false), [], "host lama tidak punya caranya");
        assert_eq!(typed('C', true, true), [DOWN(0x2E, false), UP(0x2E, false)], "Ctrl+C dari keyboard yang mulai dengan huruf besar");
        assert_eq!(typed('?', false, false), [DOWN(0x36, false), DOWN(0x35, false), UP(0x35, false), UP(0x36, false)]);
        assert_eq!(typed('\n', false, true), [DOWN(0x1C, false), UP(0x1C, false)]);
    }

    #[test]
    fn every_ascii_character_has_its_own_us_key() {
        let mut seen = HashSet::new();
        for c in ' '..='~' { assert!(seen.insert(us_key(c).unwrap_or_else(|| panic!("{c:?} tidak punya tombol"))), "{c:?}"); }
        // Dibandingkan dengan tabel Mac, yang diuji terpisah: M, titik koma, kutip, garis miring, `, \.
        assert_eq!(['m', ';', '\'', '/', '`', '\\', '=', ']'].map(|c| us_key(c).unwrap().0), [46, 41, 39, 44, 50, 42, 24, 30].map(|m| scancode(m).unwrap().0));
    }

    #[test]
    fn slow_trackpad_scrolling_is_not_lost() {
        let mut w = Wheel::default();
        let total: i32 = (0..100).filter_map(|_| w.turn(0.0, 0.1, true)).map(|i| match i { Input::Wheel { dy, .. } => dy as i32, _ => 0 }).sum();
        assert!((29..=30).contains(&total), "{total}");
        assert_eq!(Wheel::default().turn(0.0, -1.0, false), Some(Input::Wheel { dx: 0, dy: -120 }));
    }
}
