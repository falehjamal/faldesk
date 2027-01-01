//! Menampilkan hasil decode lewat GDI.
use crate::decoder::Picture;
use crate::gpu::Gpu;
use crate::view::View;
use crate::window::painted;
use anyhow::{Result, ensure};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

pub struct Presenter { hwnd: HWND, view: View, /** Berapa kali Windows meminta isinya digambar lagi. */ seen: u32 }

impl Presenter {
    /// `hwnd` berupa angka karena handle jendela dibuat di thread lain.
    pub fn new(_: &Gpu, hwnd: isize) -> Result<Self> { Ok(Self { hwnd: HWND(hwnd as *mut _), view: View::default(), seen: 0 }) }

    fn room(&self) -> Result<(u32, u32)> {
        let mut r = RECT::default();
        unsafe { GetClientRect(self.hwnd, &mut r)? };
        Ok((r.right.max(0) as u32, r.bottom.max(0) as u32))
    }

    /// Jendelanya berubah ukuran, atau isinya terhapus, sejak gambar terakhir.
    pub fn stale(&self) -> bool { self.seen != painted() || self.room().is_ok_and(|s| s != self.view.size) }

    pub fn present(&mut self, _: &Gpu, pic: &Picture, _: (u32, u32)) -> Result<()> {
        self.seen = painted();
        let size = self.room()?;
        // Diminimalkan.
        if size.0 == 0 || size.1 == 0 { self.view.size = size; return Ok(()); }
        self.view.draw(pic, size);
        let (w, h) = (size.0 as i32, size.1 as i32);
        let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        // SAFETY: `px` berisi tepat `w` kali `h` piksel 32 bit, sama dengan `info`.
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            ensure!(!dc.is_invalid(), "jendela sudah tidak ada");
            SetDIBitsToDevice(dc, 0, 0, size.0, size.1, 0, 0, 0, size.1, self.view.px.as_ptr().cast(), &info, DIB_RGB_COLORS);
            ReleaseDC(Some(self.hwnd), dc);
        }
        Ok(())
    }
}
