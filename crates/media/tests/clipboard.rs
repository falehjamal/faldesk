//! Clipboard Windows yang sebenarnya, di stasiun jendela tersendiri supaya isi
//! clipboard orang yang menjalankan tes ini tidak tersentuh.
#![cfg(windows)]
use arboard::{Clipboard, ImageData, SetExtWindows};
use rf_media::clip::{count, read, write};
use rf_proto::files::Kind;
use std::ffi::c_void;
use std::ptr::null;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP};
use windows::core::w;

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowStationW(name: *const u16, flags: u32, access: u32, attrs: *const c_void) -> *mut c_void;
    fn SetProcessWindowStation(station: *mut c_void) -> i32;
    fn GetProcessWindowStation() -> *mut c_void;
    fn GetUserObjectInformationW(object: *mut c_void, index: i32, out: *mut u16, len: u32, needed: *mut u32) -> i32;
    fn CreateDesktopW(name: *const u16, device: *const u16, mode: *const c_void, flags: u32, access: u32, attrs: *const c_void) -> *mut c_void;
    fn SetThreadDesktop(desk: *mut c_void) -> i32;
}

const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;

fn set(format: u32, data: &[u8]) {
    unsafe {
        OpenClipboard(None).unwrap();
        EmptyClipboard().unwrap();
        let h = GlobalAlloc(GMEM_MOVEABLE, data.len()).unwrap();
        std::ptr::copy_nonoverlapping(data.as_ptr(), GlobalLock(h).cast(), data.len());
        let _ = GlobalUnlock(h);
        SetClipboardData(format, Some(HANDLE(h.0))).unwrap();
        CloseClipboard().unwrap();
    }
}

fn has(format: u32) -> bool { unsafe { IsClipboardFormatAvailable(format).is_ok() } }

#[test]
fn real_windows_clipboard() {
    unsafe {
        let own = CreateWindowStationW(null(), 0, 0x37F, null());
        let (mut name, mut n) = ([0u16; 100], 0);
        assert!(!own.is_null() && SetProcessWindowStation(own) != 0 && GetUserObjectInformationW(GetProcessWindowStation(), 2, name.as_mut_ptr(), 200, &mut n) != 0);
        let name = String::from_utf16_lossy(&name[..n as usize / 2 - 1]);
        println!("stasiun {name}");
        assert!(!name.eq_ignore_ascii_case("WinSta0"), "clipboard pengguna akan tertimpa");
        // Stasiunnya bisa sama dengan milik tes sebelumnya.
        OpenClipboard(None).unwrap();
        EmptyClipboard().unwrap();
        CloseClipboard().unwrap();
    }
    assert!(read().unwrap().is_none());

    let before = count();
    write(Kind::Text, "satu\ndua é 😀".as_bytes()).unwrap();
    assert_ne!(count(), before);
    assert_eq!(Clipboard::new().unwrap().get_text().unwrap(), "satu\r\ndua é 😀", "Notepad lama butuh CRLF");
    let after = count();
    assert_eq!(read().unwrap(), Some((Kind::Text, "satu\ndua é 😀".into())));
    assert_eq!(count(), after, "membaca tidak boleh terhitung menyalin");

    // Gambar: aplikasi lama membaca DIB, yang baru PNG.
    let px: Vec<u8> = (0..64 * 48u32).flat_map(|n| [n as u8, (n / 64) as u8, 200, 255]).collect();
    Clipboard::new().unwrap().set_image(ImageData { width: 64, height: 48, bytes: px.clone().into() }).unwrap();
    let Some((Kind::Image, png)) = read().unwrap() else { panic!("gambar tidak terbaca") };
    write(Kind::Text, b"sela").unwrap();
    write(Kind::Image, &png).unwrap();
    assert!(has(CF_DIBV5) && has(CF_DIB) && has(unsafe { RegisterClipboardFormatW(w!("PNG")) }));
    let back = Clipboard::new().unwrap().get_image().unwrap();
    assert!((back.width, back.height) == (64, 48) && *back.bytes == *px);

    // Seperti tombol Print Screen: DIB 32 bit dari bawah ke atas, dengan alfa yang tidak diisi.
    let mut dib = vec![];
    for v in [40u32, 2, 2, 1 | 32 << 16, 0, 16, 0, 0, 0, 0] { dib.extend(v.to_le_bytes()); }
    for (b, g, r) in [(1, 2, 3), (4, 5, 6), (7, 8, 9), (10, 11, 12)] { dib.extend([b, g, r, 0]); }
    set(CF_DIB, &dib);
    let Some((Kind::Image, png)) = read().unwrap() else { panic!("tangkapan layar tidak terbaca") };
    write(Kind::Image, &png).unwrap();
    assert_eq!(*Clipboard::new().unwrap().get_image().unwrap().bytes, [9, 8, 7, 255, 12, 11, 10, 255, 3, 2, 1, 255, 6, 5, 4, 255]);

    // Yang ditandai pengelola password tidak pernah terbaca.
    let mut c = Clipboard::new().unwrap();
    c.set().exclude_from_monitoring().text("rahasia").unwrap();
    assert!(read().unwrap().is_none());
    c.set().exclude_from_history().text("rahasia").unwrap();
    assert!(read().unwrap().is_none());
    c.set().text("biasa").unwrap();
    assert!(read().unwrap().is_some());

    // File yang disalin di Explorer bukan teks.
    c.set().file_list(&[std::env::current_exe().unwrap()]).unwrap();
    assert!(read().unwrap().is_none());

    // Sedang dibuka aplikasi lain: galat, supaya dicoba lagi, bukan dianggap kosong.
    c.set().text("ditahan").unwrap();
    let (held, hold) = std::sync::mpsc::channel();
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let t = std::thread::spawn(move || unsafe {
        // Tanpa jendela pemilik, Windows menganggapnya pembuka yang sama.
        let desk = CreateDesktopW(w!("uji").as_ptr(), null(), null(), 0, 0x1000_0000, null());
        assert!(!desk.is_null() && SetThreadDesktop(desk) != 0);
        let owner = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP, 0, 0, 1, 1, None, None, None, None).unwrap();
        OpenClipboard(Some(owner)).unwrap();
        held.send(()).unwrap();
        let _ = wait.recv();
        let _ = CloseClipboard();
    });
    hold.recv().unwrap();
    assert!(read().is_err(), "clipboard yang sedang dipakai dianggap kosong");
    drop(done);
    t.join().unwrap();
    assert!(read().unwrap().is_some());

    // Layar 4K, untuk melihat lamanya.
    let px: Vec<u8> = (0..3840 * 2160u32).flat_map(|n| [(n / 97) as u8, (n / 3840) as u8, (n % 251) as u8, 255]).collect();
    c.set_image(ImageData { width: 3840, height: 2160, bytes: px.into() }).unwrap();
    let t = std::time::Instant::now();
    let (_, png) = read().unwrap().unwrap();
    let (a, t) = (t.elapsed(), std::time::Instant::now());
    write(Kind::Image, &png).unwrap();
    println!("4K: dibaca {a:?}, {} KB, dipasang {:?}", png.len() / 1024, t.elapsed());
}
