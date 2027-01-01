//! Clipboard sistem: teks polos dan gambar. Di luar sini teks selalu memakai `\n`,
//! dan gambar selalu PNG, jadi sama untuk Windows, macOS, dan Android.
use anyhow::{Context, Result, bail, ensure};
#[cfg(not(target_os = "linux"))]
use arboard::Clipboard;
use arboard::{Error, ImageData};
use image::codecs::png::{PngDecoder, PngEncoder};
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder};
use rf_proto::files::Kind;
use std::io::Cursor;

pub use sys::count;

/// Layar 8K. Yang lebih besar tidak dikirim, dan tidak dibuka bila datang dari luar.
const MAX_PIXELS: u64 = 7680 * 4320;

/// Isi clipboard yang boleh dibagikan. `None`: kosong, bukan teks atau gambar, atau
/// ditandai rahasia. Galat berarti sedang dipakai aplikasi lain; coba lagi nanti.
pub fn read() -> Result<Option<(Kind, Vec<u8>)>> {
    if sys::private()? { return Ok(None); }
    let mut c = open()?;
    // Yang bisa keduanya, misalnya sel Excel, lebih berguna sebagai teks.
    match c.get_text() {
        // Teks di samping file hanya namanya. Gambarnya boleh: Firefox menaruh keduanya.
        Ok(_) if sys::files() => {}
        Ok(t) if !t.is_empty() => return Ok(Some((Kind::Text, t.replace("\r\n", "\n").into_bytes()))),
        Err(e @ Error::ClipboardOccupied) => return Err(e.into()),
        _ => {}
    }
    match c.get_image() {
        Ok(i) if i.width as u64 * i.height as u64 <= MAX_PIXELS => Ok(Some((Kind::Image, png(i)?))),
        Err(e @ Error::ClipboardOccupied) => Err(e.into()),
        _ => Ok(None),
    }
}

pub fn write(kind: Kind, data: &[u8]) -> Result<()> {
    let mut c = open()?;
    match kind {
        Kind::Text => {
            let t = std::str::from_utf8(data).context("teks rusak")?;
            c.set_text(if cfg!(windows) { t.replace('\n', "\r\n") } else { t.into() })?;
        }
        Kind::Image => c.set_image(pixels(data)?)?,
    }
    Ok(())
}

#[cfg(target_os = "linux")]
use sys::open;
#[cfg(not(target_os = "linux"))]
fn open() -> Result<Clipboard> { Ok(Clipboard::new()?) }

fn png(mut i: ImageData) -> Result<Vec<u8>> {
    // Sebagian aplikasi Windows membiarkan alfanya nol, padahal gambarnya tidak tembus pandang.
    if i.bytes.iter().skip(3).step_by(4).all(|a| *a == 0) { i.bytes.to_mut().iter_mut().skip(3).step_by(4).for_each(|a| *a = 255); }
    let mut out = vec![];
    PngEncoder::new(&mut out).write_image(&i.bytes, i.width as u32, i.height as u32, ExtendedColorType::Rgba8)?;
    Ok(out)
}

fn pixels(png: &[u8]) -> Result<ImageData<'static>> {
    let d = PngDecoder::new(Cursor::new(png)).context("gambar rusak")?;
    let (w, h) = d.dimensions();
    if w == 0 || h == 0 { bail!("gambar kosong"); }
    // Diperiksa sebelum dibuka: PNG kecil bisa berisi gambar yang menghabiskan RAM.
    ensure!(w as u64 * h as u64 <= MAX_PIXELS, "gambar terlalu besar");
    let bytes = DynamicImage::from_decoder(d).context("gambar rusak")?.into_rgba8().into_raw();
    Ok(ImageData { width: w as usize, height: h as usize, bytes: bytes.into() })
}

#[cfg(windows)]
mod sys {
    use anyhow::Result;
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::CF_HDROP;
    use windows::core::{PCWSTR, w};

    /// Berubah setiap kali ada yang menyalin. Hanya membaca angka, jadi murah.
    pub fn count() -> u64 { unsafe { GetClipboardSequenceNumber() as u64 } }

    pub fn files() -> bool { unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32) }.is_ok() }

    /// Pengelola password menandai salinannya supaya tidak dicatat atau dibagikan.
    pub fn private() -> Result<bool> {
        let named = |n: PCWSTR| unsafe { let f = RegisterClipboardFormatW(n); IsClipboardFormatAvailable(f).is_ok().then_some(f) };
        if named(w!("ExcludeClipboardContentFromMonitorProcessing")).or_else(|| named(w!("Clipboard Viewer Ignore"))).is_some() { return Ok(true); }
        let Some(history) = named(w!("CanIncludeInClipboardHistory")) else { return Ok(false) };
        // SAFETY: datanya milik clipboard dan sah sampai ditutup; ukurannya diperiksa dulu.
        unsafe {
            OpenClipboard(None)?;
            let zero = GetClipboardData(history).is_ok_and(|h| {
                let h = HGLOBAL(h.0);
                let p = GlobalLock(h).cast::<u32>();
                let zero = !p.is_null() && GlobalSize(h) >= 4 && p.read_unaligned() == 0;
                let _ = GlobalUnlock(h);
                zero
            });
            let _ = CloseClipboard();
            Ok(zero)
        }
    }
}

#[cfg(target_os = "linux")]
#[path = "linux/clip.rs"]
mod sys;

#[cfg(target_os = "macos")]
mod sys {
    use anyhow::Result;
    use objc2_app_kit::NSPasteboard;

    /// Berubah setiap kali ada yang menyalin. Hanya membaca angka, jadi murah.
    pub fn count() -> u64 { NSPasteboard::generalPasteboard().changeCount() as u64 }

    /// Sudah ditolak seluruhnya di `private`: Finder juga menaruh gambar ikonnya.
    pub fn files() -> bool { false }

    /// Pengelola password menandai salinannya (nspasteboard.org).
    pub fn private() -> Result<bool> {
        const SKIP: [&str; 4] = ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType", "com.agilebits.onepassword", "public.file-url"];
        Ok(NSPasteboard::generalPasteboard().types().is_some_and(|t| t.iter().any(|t| SKIP.contains(&&*t.to_string()))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(w: usize, h: usize, alpha: u8) -> ImageData<'static> {
        ImageData { width: w, height: h, bytes: (0..w * h).flat_map(|n| [n as u8, (n >> 8) as u8, (n * 7) as u8, alpha]).collect::<Vec<_>>().into() }
    }

    #[test]
    fn pictures_survive_the_trip_and_bad_ones_are_refused() {
        let i = sample(300, 200, 255);
        let sent = png(i.clone()).unwrap();
        assert!(sent.starts_with(b"\x89PNG"));
        let back = pixels(&sent).unwrap();
        assert!((back.width, back.height) == (300, 200) && back.bytes == i.bytes);
        // Setengah tembus pandang tetap apa adanya, tapi yang seluruhnya nol berarti lupa diisi.
        assert!(pixels(&png(sample(4, 4, 128)).unwrap()).unwrap().bytes == sample(4, 4, 128).bytes);
        assert!(pixels(&png(sample(4, 4, 0)).unwrap()).unwrap().bytes == sample(4, 4, 255).bytes);
        assert!(pixels(&sent[..sent.len() / 2]).is_err() && pixels(b"bukan gambar").is_err() && pixels(b"").is_err());
        // Ukuran di kepala PNG dinaikkan menjadi 60000x60000; isinya tetap kecil.
        let mut bomb = sent.clone();
        for at in [16, 20] { bomb[at..at + 4].copy_from_slice(&60_000u32.to_be_bytes()); }
        let mut crc = !0u32;
        for b in &bomb[12..29] { crc ^= *b as u32; for _ in 0..8 { crc = if crc & 1 == 1 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 }; } }
        bomb[29..33].copy_from_slice(&(!crc).to_be_bytes());
        assert_eq!(pixels(&bomb).err().unwrap().to_string(), "gambar terlalu besar");
    }

    /// Clipboard X11 sungguhan, lewat program lain (`xclip`) supaya perpindahannya nyata.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "mengganti isi clipboard"]
    fn real_linux_clipboard() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let pause = || std::thread::sleep(std::time::Duration::from_millis(300));
        let before = count();
        pause();
        write(Kind::Text, "satu\ndua é 😀".as_bytes()).unwrap();
        pause();
        assert_ne!(count(), before);
        assert_eq!(read().unwrap(), Some((Kind::Text, "satu\ndua é 😀".into())));
        let out = Command::new("xclip").args(["-o", "-selection", "clipboard", "-t", "UTF8_STRING"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "satu\ndua é 😀", "tidak terbaca program lain");
        let sent = png(sample(300, 200, 255)).unwrap();
        write(Kind::Image, &sent).unwrap();
        let Some((Kind::Image, back)) = read().unwrap() else { panic!("gambar tidak terbaca") };
        assert!(pixels(&back).unwrap().bytes == pixels(&sent).unwrap().bytes);
        for (kind, seen) in [("UTF8_STRING", true), ("x-kde-passwordManagerHint", false), ("text/uri-list", false)] {
            let now = count();
            // Ia tetap hidup di latar belakang, jadi tidak boleh menahan keluaran tes ini.
            let mut c = Command::new("xclip").args(["-i", "-selection", "clipboard", "-t", kind]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            c.stdin.take().unwrap().write_all(b"file:///tmp").unwrap();
            c.wait().unwrap();
            pause();
            assert_ne!(count(), now);
            assert_eq!(read().unwrap().is_some(), seen, "{kind}");
        }
    }

    /// Hanya diminta di GitHub Actions; di Windows ada `tests/clipboard.rs`, yang memakai clipboard terpisah.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "mengganti isi clipboard"]
    fn real_mac_clipboard() {
        use objc2_app_kit::NSPasteboard;
        use objc2_foundation::NSString;
        let before = count();
        write(Kind::Text, "satu\ndua é 😀".as_bytes()).unwrap();
        assert_ne!(count(), before);
        assert_eq!(read().unwrap(), Some((Kind::Text, "satu\ndua é 😀".into())));
        let sent = png(sample(300, 200, 255)).unwrap();
        write(Kind::Image, &sent).unwrap();
        let Some((Kind::Image, back)) = read().unwrap() else { panic!("gambar tidak terbaca") };
        assert!((pixels(&back).unwrap().width, pixels(&back).unwrap().height) == (300, 200));
        for kind in ["org.nspasteboard.ConcealedType", "public.file-url"] {
            write(Kind::Text, b"rahasia").unwrap();
            assert!(read().unwrap().is_some());
            NSPasteboard::generalPasteboard().setString_forType(&NSString::from_str("file:///tmp"), &NSString::from_str(kind));
            assert!(read().unwrap().is_none(), "{kind} ikut terbaca");
        }
    }
}
