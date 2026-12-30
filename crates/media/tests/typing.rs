//! Huruf dari keyboard HP benar-benar terketik di aplikasi Windows.
#![cfg(windows)]
use rf_media::input::Injector;
use rf_media::keys::typed;
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

fn pump(time: Duration) {
    let (t, mut m) = (Instant::now(), MSG::default());
    while t.elapsed() < time {
        unsafe { while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { let _ = TranslateMessage(&m); DispatchMessageW(&m); } }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "membuka jendela dan mengetik sungguhan"]
fn phone_typing_reaches_a_real_text_box() {
    unsafe {
        let edit = CreateWindowExW(WS_EX_TOPMOST, w!("EDIT"), w!(""), WS_POPUP | WS_VISIBLE | WS_BORDER | WINDOW_STYLE(ES_MULTILINE as u32), 200, 200, 400, 100, None, None, None, None).unwrap();
        let (me, front) = (GetCurrentThreadId(), GetWindowThreadProcessId(GetForegroundWindow(), None));
        let _ = AttachThreadInput(me, front, true);
        let _ = SetForegroundWindow(edit);
        let _ = SetFocus(Some(edit));
        let _ = AttachThreadInput(me, front, false);
        pump(Duration::from_millis(200));
        let mut inj = Injector::new(rf_media::RECT::default());
        // (huruf, Ctrl ditahan, host mengenal teks)
        let wanted = "Halo, é ñ 你 😀? {ok}\\~";
        for c in wanted.chars().map(|c| (c, true)).chain([('\n', true), ('B', false), ('i', false), ('?', false), ('x', false), ('\u{8}', false)]) {
            // Jangan pernah mengetik ke jendela milik orang lain.
            if GetForegroundWindow() != edit { let _ = DestroyWindow(edit); panic!("jendela uji tidak di depan; tidak jadi mengetik"); }
            for i in typed(c.0, false, c.1) { inj.apply(i); }
            pump(Duration::from_millis(15));
        }
        pump(Duration::from_millis(100));
        let mut got = [0u16; 200];
        let n = GetWindowTextW(edit, &mut got) as usize;
        let _ = DestroyWindow(edit);
        assert_eq!(String::from_utf16_lossy(&got[..n]), format!("{wanted}\r\nBi?"));
    }
}
