//! Menangkap layar lewat GDI, yang ada di semua versi Windows. Tidak ada kabar saat
//! layarnya berubah, jadi gambarnya diambil berkala dan dibandingkan dengan yang terakhir.
use crate::awake::light_up;
use crate::gpu::{Gpu, Texture};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Dwm::DwmIsCompositionEnabled;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::BOOL;

/// Jarak antar tangkapan selama layarnya berubah, lalu setelah diam sebentar.
const BUSY: Duration = Duration::from_millis(33);
const CALM: Duration = Duration::from_millis(66);
const SETTLED: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grab {
    New,
    Same,
    /// Ukuran layar berubah: encoder harus dibuat ulang.
    Resized,
}

/// Bitmap yang bisa ditulis GDI dan dibaca langsung.
struct Canvas { dc: HDC, bmp: HBITMAP, old: HGDIOBJ, bits: *const u8, size: (u32, u32) }

impl Canvas {
    fn new((w, h): (u32, u32)) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        unsafe {
            let (dc, mut bits) = (CreateCompatibleDC(None), std::ptr::null_mut());
            ensure!(!dc.is_invalid(), "GDI menolak");
            let bmp = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) { Ok(b) => b, Err(e) => { let _ = DeleteDC(dc); return Err(e).context("bitmap layar"); } };
            Ok(Self { dc, old: SelectObject(dc, bmp.into()), bmp, bits: bits.cast(), size: (w, h) })
        }
    }

    fn px(&self) -> &[u8] {
        // SAFETY: `bits` menunjuk bitmap 32 bit seukuran ini, yang hidup selama `self`.
        unsafe { let _ = GdiFlush(); std::slice::from_raw_parts(self.bits, self.size.0 as usize * self.size.1 as usize * 4) }
    }
}

impl Drop for Canvas { fn drop(&mut self) { unsafe { SelectObject(self.dc, self.old); let _ = DeleteObject(self.bmp.into()); let _ = DeleteDC(self.dc); } } }

pub struct Capture { index: usize, at: RECT, canvas: Canvas, last: Texture, fresh: bool, next: Instant, moved: Instant, looked: Instant, blocked: bool }

fn size_of_rect(r: RECT) -> (u32, u32) { ((r.right - r.left).max(2) as u32, (r.bottom - r.top).max(2) as u32) }

/// Letak semua monitor, yang utama lebih dulu.
fn monitors() -> Vec<RECT> {
    unsafe extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, to: LPARAM) -> BOOL {
        unsafe {
            let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(m, &mut i).as_bool() { (*(to.0 as *mut Vec<(bool, RECT)>)).push((i.dwFlags & MONITORINFOF_PRIMARY == 0, i.rcMonitor)); }
        }
        true.into()
    }
    let mut all: Vec<(bool, RECT)> = vec![];
    unsafe { let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut all as isize)); }
    all.sort_by_key(|m| m.0);
    all.into_iter().map(|m| m.1).collect()
}

impl Capture {
    pub fn open(index: usize) -> Result<(Gpu, Self)> {
        light_up();
        let at = monitors().get(index).copied().with_context(|| format!("monitor {index} tidak ditemukan"))?;
        let (size, now) = (size_of_rect(at), Instant::now());
        Ok((Gpu, Self { index, at, canvas: Canvas::new(size)?, last: Texture::empty(size), fresh: true, next: now, moved: now, looked: now, blocked: false }))
    }

    pub fn size(&self) -> (u32, u32) { self.last.size }
    /// Sedang tidak bisa menangkap, misalnya karena layarnya terkunci.
    pub fn blocked(&self) -> bool { self.blocked }
    pub fn texture(&self) -> &Texture { &self.last }
    /// Letak monitor di desktop virtual, untuk memetakan mouse.
    pub fn desktop_rect(&self) -> Result<RECT> { Ok(self.at) }

    pub fn grab(&mut self, _: &Gpu, timeout: Duration) -> Result<Grab> {
        let wait = self.next.saturating_duration_since(Instant::now());
        if wait > timeout { std::thread::sleep(timeout); return Ok(Grab::Same); }
        std::thread::sleep(wait);
        let now = Instant::now();
        if now - self.looked > Duration::from_millis(500) {
            self.looked = now;
            // Kosong selama ganti resolusi: coba lagi nanti.
            if let Some(at) = monitors().get(self.index).copied() { self.at = at; }
        }
        let resized = size_of_rect(self.at) != self.canvas.size;
        if resized { self.canvas = Canvas::new(size_of_rect(self.at))?; }
        self.blocked = !self.shoot();
        self.next = now + if self.moved.elapsed() > SETTLED { CALM } else { BUSY };
        // Normal selama UAC atau layar kunci.
        if self.blocked && !resized { return Ok(Grab::Same); }
        if resized {
            self.last = Texture::from_bgra(self.canvas.size, self.canvas.px())?;
            (self.moved, self.fresh) = (now, false);
            return Ok(Grab::Resized);
        }
        let row = self.canvas.size.0 as usize * 4;
        let mut changed = std::mem::take(&mut self.fresh);
        for (new, old) in self.canvas.px().chunks_exact(row).zip(self.last.px.get_mut().chunks_exact_mut(row)) {
            if new != &*old { old.copy_from_slice(new); changed = true; }
        }
        if !changed { return Ok(Grab::Same); }
        self.moved = now;
        Ok(Grab::New)
    }

    fn shoot(&self) -> bool {
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() { return false; }
            // Tanpa Aero, jendela tembus pandang hanya ikut bila diminta. Dengan Aero permintaan itu membuat kursor berkedip.
            let aero = DwmIsCompositionEnabled().is_ok_and(|b| b.as_bool());
            let how = if aero { SRCCOPY } else { SRCCOPY | CAPTUREBLT };
            let (w, h) = self.canvas.size;
            let ok = BitBlt(self.canvas.dc, 0, 0, w as i32, h as i32, Some(screen), self.at.left, self.at.top, how).is_ok();
            ReleaseDC(None, screen);
            ok
        }
    }
}
