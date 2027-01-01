//! Mencegah komputer tidur sendiri. Komputer yang tidur memutus sesi, dan tidak
//! bisa dihubungi lagi sampai ada yang menyalakannya.
//!
//! Yang dicegah hanya tidur karena lama tidak dipakai. Menutup laptop, menekan
//! tombol daya, atau memilih Tidur tetap menidurkannya.
pub use sys::{Awake, light_up};
use std::sync::{Mutex, Once};

/// Opsi "Tetap siap": diminta atau tidak, sedang tercolok listrik atau tidak, dan
/// penahannya, yang hanya ada bila keduanya ya.
struct Ready { wanted: bool, plugged: bool, held: Option<Awake> }

static READY: Mutex<Ready> = Mutex::new(Ready { wanted: false, plugged: false, held: None });

/// Selama `on`, komputer ini tidak tidur sendiri selagi tercolok listrik.
/// Layarnya tetap boleh padam.
pub fn stay_ready(on: bool) {
    static WATCH: Once = Once::new();
    // Baru mendengarkan kabar listrik setelah opsinya pernah dinyalakan.
    if on { WATCH.call_once(|| sys::on_power(|plugged| settle(|r| r.plugged = plugged))); }
    settle(|r| r.wanted = on);
}

fn settle(change: impl FnOnce(&mut Ready)) {
    let mut r = READY.lock().unwrap();
    change(&mut r);
    let hold = r.wanted && r.plugged;
    if hold != r.held.is_some() {
        tracing::info!("{}", if hold { "tetap siap: komputer ini tidak akan tidur sendiri" } else { "komputer ini boleh tidur lagi" });
        r.held = hold.then(|| Awake::new(false));
    }
}

#[cfg(windows)]
mod sys {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Power::*;
    use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, POWER_REQUEST_CONTEXT_VERSION};
    use windows::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput};
    use windows::Win32::UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_POWERSETTINGCHANGE};
    use windows::core::{Owned, PWSTR, w};

    /// Selama nilai ini hidup, PC tidak tidur sendiri.
    pub struct Awake(#[allow(dead_code)] Option<Owned<HANDLE>>);
    // SAFETY: pegangan milik proses, bisa dipakai dan ditutup dari thread mana pun.
    unsafe impl Send for Awake {}

    impl Awake {
        /// `screen`: layarnya juga tidak padam. Yang sudah padam tidak ikut menyala; itu tugas `light_up`.
        pub fn new(screen: bool) -> Self {
            // SAFETY: teksnya tetap, dan pegangannya baru ditutup saat dilepas; itu
            // sekaligus mengakhiri permintaannya.
            let r = unsafe {
                let why = REASON_CONTEXT { Version: POWER_REQUEST_CONTEXT_VERSION, Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING, Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(w!("FalDesk").as_ptr().cast_mut()) } };
                PowerCreateRequest(&why).and_then(|h| {
                    let h = Owned::new(h);
                    PowerSetRequest(*h, PowerRequestSystemRequired)?;
                    if screen { PowerSetRequest(*h, PowerRequestDisplayRequired)?; }
                    Ok(h)
                })
            };
            Self(r.inspect_err(|e| tracing::warn!("mencegah tidur: {e}")).ok())
        }
    }

    /// Menyalakan layar yang padam, seperti saat mouse digerakkan.
    pub fn light_up() {
        let still = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } } };
        unsafe { SendInput(&[still], size_of::<INPUT>() as i32) };
    }

    /// Dipanggil sekarang, lalu setiap kali listriknya dicolok atau dicabut, sampai
    /// aplikasinya ditutup.
    pub fn on_power(f: fn(bool)) {
        unsafe extern "system" fn heard(f: *const core::ffi::c_void, kind: u32, setting: *const core::ffi::c_void) -> u32 {
            // SAFETY: `f` fungsi yang didaftarkan di bawah, dan isi kabar ini satu angka
            // 32 bit yang mungkin tidak rata.
            unsafe {
                if kind == PBT_POWERSETTINGCHANGE && let Some(s) = setting.cast::<POWERBROADCAST_SETTING>().as_ref() {
                    std::mem::transmute::<*const core::ffi::c_void, fn(bool)>(f)(s.Data.as_ptr().cast::<u32>().read_unaligned() == PoAc.0 as u32);
                }
            }
            0
        }
        let to = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(heard), Context: f as *mut core::ffi::c_void };
        let mut handle = std::ptr::null_mut();
        // SAFETY: Windows menyalin isi `to`, dan pendaftarannya tidak pernah dicabut.
        let r = unsafe { PowerSettingRegisterNotification(&GUID_ACDC_POWER_SOURCE, DEVICE_NOTIFY_CALLBACK, HANDLE((&raw const to).cast_mut().cast()), &mut handle) };
        if r.is_err() { tracing::warn!("kabar listrik tidak tersedia: {r:?}"); }
    }
}

#[cfg(target_os = "linux")]
#[path = "linux/awake.rs"]
mod sys;

#[cfg(target_os = "macos")]
mod sys {
    use block2::{Block, RcBlock};
    use dispatch2::DispatchQueue;
    use objc2_core_foundation::CFString;
    use std::ffi::{CStr, c_char};

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(kind: &CFString, level: u32, name: &CFString, id: *mut u32) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
        fn IOPMAssertionDeclareUserActivity(name: &CFString, kind: i32, id: *mut u32) -> i32;
        fn IOPSGetTimeRemainingEstimate() -> f64;
    }
    unsafe extern "C" { fn notify_register_dispatch(name: *const c_char, token: *mut i32, queue: &DispatchQueue, handler: &Block<dyn Fn(i32)>) -> u32; }

    /// Selama nilai ini hidup, Mac tidak tidur sendiri.
    pub struct Awake(Option<u32>);

    impl Awake {
        /// `screen`: layarnya juga tidak padam. Yang sudah padam tidak ikut menyala; itu tugas `light_up`.
        pub fn new(screen: bool) -> Self {
            let kind = CFString::from_static_str(if screen { "PreventUserIdleDisplaySleep" } else { "PreventUserIdleSystemSleep" });
            let mut id = 0;
            // SAFETY: `id` ditulis selama pemanggilan; 255 berarti menyala.
            let r = unsafe { IOPMAssertionCreateWithName(&kind, 255, &CFString::from_static_str("FalDesk"), &mut id) };
            if r != 0 { tracing::warn!("mencegah tidur: {r}"); }
            Self((r == 0).then_some(id))
        }
    }

    impl Drop for Awake {
        // SAFETY: nomornya dari `IOPMAssertionCreateWithName`, dan hanya dilepas sekali.
        fn drop(&mut self) { if let Some(id) = self.0 { unsafe { IOPMAssertionRelease(id) }; } }
    }

    /// Menyalakan layar yang padam, seperti saat mouse digerakkan.
    pub fn light_up() {
        let mut id = 0;
        // SAFETY: `id` ditulis selama pemanggilan; 0 berarti pengguna di komputer ini.
        let r = unsafe { IOPMAssertionDeclareUserActivity(&CFString::from_static_str("FalDesk"), 0, &mut id) };
        if r != 0 { tracing::debug!("menyalakan layar: {r}"); }
    }

    /// Dipanggil sekarang, lalu setiap kali listriknya dicolok atau dicabut, sampai
    /// aplikasinya ditutup.
    pub fn on_power(f: fn(bool)) {
        const CHANGED: &CStr = c"com.apple.system.powersources.source";
        /// Jawaban bila listriknya tidak terbatas.
        const UNLIMITED: f64 = -2.0;
        // SAFETY: hanya membaca angka.
        let tell = move || f(unsafe { IOPSGetTimeRemainingEstimate() } == UNLIMITED);
        let (mut token, heard) = (0, RcBlock::new(move |_: i32| tell()));
        // SAFETY: penutupnya disalin macOS, dan pendaftarannya tidak pernah dicabut.
        let r = unsafe { notify_register_dispatch(CHANGED.as_ptr(), &mut token, &DispatchQueue::new("app.faldesk.listrik", None), &heard) };
        if r != 0 { tracing::warn!("kabar listrik tidak tersedia: {r}"); }
        tell();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// (sistem ditahan, layar ditahan). Windows menjawab untuk seluruh PC, macOS untuk proses ini saja.
    #[cfg(windows)]
    fn held() -> (bool, bool) {
        use windows::Win32::System::Power::{CallNtPowerInformation, SystemExecutionState};
        let mut v = 0u32;
        assert!(unsafe { CallNtPowerInformation(SystemExecutionState, None, 0, Some((&raw mut v).cast()), 4) }.is_ok());
        (v & 1 != 0, v & 2 != 0)
    }
    #[cfg(target_os = "macos")]
    fn held() -> (bool, bool) {
        let out = std::process::Command::new("/usr/bin/pmset").args(["-g", "assertions"]).output().unwrap();
        let (all, me) = (String::from_utf8_lossy(&out.stdout).into_owned(), format!("pid {}(", std::process::id()));
        let has = |kind: &str| all.lines().any(|l| l.contains(&me) && l.contains(kind));
        // Layar yang menyala sekaligus menahan sistemnya.
        (has("PreventUserIdleSystemSleep") || has("PreventUserIdleDisplaySleep"), has("PreventUserIdleDisplaySleep"))
    }

    /// Yang menahan layar milik desktopnya, yang tidak ada di tempat tes ini berjalan.
    #[cfg(target_os = "linux")]
    fn held() -> (bool, bool) {
        let out = std::process::Command::new("systemd-inhibit").args(["--list", "--no-legend", "--no-pager"]).output().unwrap();
        let me = std::process::id().to_string();
        let on = String::from_utf8_lossy(&out.stdout).lines().any(|l| l.contains("FalDesk") && l.split_whitespace().any(|w| w == me));
        (on, on)
    }

    fn until(what: &str, ok: impl Fn() -> bool) {
        let t = Instant::now();
        while !ok() { assert!(t.elapsed() < Duration::from_secs(10), "tidak terjadi: {what}; sekarang {:?}", held()); std::thread::sleep(Duration::from_millis(50)); }
    }

    /// Satu tes, karena keadaannya milik seluruh proses.
    #[test]
    fn the_system_is_held_awake_only_while_asked() {
        let before = held();
        // Aplikasi lain, misalnya pemutar video, juga bisa sedang menahannya.
        let released = || (!held().0 || before.0) && (!held().1 || before.1);
        let a = Awake::new(false);
        until("sistem ditahan", || held().0);
        drop(a);
        let a = Awake::new(true);
        until("layar ikut ditahan", || held() == (true, true));
        // Sesi berpindah thread, jadi melepasnya juga harus bisa dari thread lain.
        std::thread::spawn(move || drop(a)).join().unwrap();
        until("dilepas", released);

        stay_ready(true);
        // Kabar listrik pertama datang sebentar kemudian.
        std::thread::sleep(Duration::from_millis(500));
        let r = |f: fn(&Ready) -> bool| f(&READY.lock().unwrap());
        let plugged = r(|r| r.plugged);
        println!("tercolok listrik: {plugged}");
        assert_eq!(r(|r| r.held.is_some()), plugged, "hanya menahan selagi tercolok listrik");
        for now in [false, true] {
            settle(|r| r.plugged = now);
            if now { until("tetap siap", || held().0); } else { until("baterai: boleh tidur", released); }
        }
        stay_ready(false);
        until("opsinya dimatikan", released);
    }
}
