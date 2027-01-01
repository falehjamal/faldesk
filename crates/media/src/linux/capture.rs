//! Menangkap layar X11. Server X mengabarkan tiap perubahan (DAMAGE), jadi layar yang
//! diam tidak memakai CPU sama sekali.
use crate::awake::light_up;
use crate::gpu::{Gpu, RECT, Texture};
use crate::x11::{Shared, check_format, connect, wait};
use anyhow::{Context, Result};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::damage::{ConnectionExt as _, ReportLevel};
use x11rb::protocol::randr::{ConnectionExt as _, NotifyMask};
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, Window};
use x11rb::rust_connection::RustConnection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grab {
    New,
    Same,
    /// Ukuran layar berubah: encoder harus dibuat ulang.
    Resized,
}

/// Jarak terpendek antar tangkapan; kabar perubahan bisa datang ribuan kali sedetik.
const PACE: Duration = Duration::from_millis(15);

pub struct Capture { conn: RustConnection, root: Window, index: usize, at: RECT, last: Texture, seg: Option<u32>, damage: u32, dirty: bool, moved: bool, next: Instant }

fn monitors(c: &RustConnection, root: Window) -> Result<Vec<RECT>> {
    let mut all = c.randr_get_monitors(root, true)?.reply()?.monitors;
    all.sort_by_key(|m| !m.primary);
    Ok(all.iter().map(|m| RECT { left: m.x as i32, top: m.y as i32, right: m.x as i32 + m.width as i32, bottom: m.y as i32 + m.height as i32 }).collect())
}

fn size_of(r: RECT) -> (u32, u32) { ((r.right - r.left) as u32, (r.bottom - r.top) as u32) }

/// Tanpa memori bersama gambarnya lewat soket: lebih lambat, tapi tetap jalan.
fn canvas(c: &RustConnection, size: (u32, u32)) -> (Texture, Option<u32>) {
    match Shared::new(c, size.0 as usize * size.1 as usize * 4) {
        Ok(s) => { let seg = s.seg; (Texture { size, px: Box::new(s) }, Some(seg)) }
        Err(e) => { tracing::warn!("{e:#}"); (Texture::empty(size), None) }
    }
}

impl Capture {
    pub fn open(index: usize) -> Result<(Gpu, Self)> {
        light_up();
        let (conn, screen) = connect()?;
        check_format(&conn, &screen)?;
        let root = screen.root;
        conn.randr_query_version(1, 5)?.reply().context("server X tanpa RandR")?;
        conn.damage_query_version(1, 1)?.reply().context("server X tanpa DAMAGE")?;
        conn.randr_select_input(root, NotifyMask::SCREEN_CHANGE | NotifyMask::CRTC_CHANGE)?;
        let at = monitors(&conn, root)?.get(index).copied().with_context(|| format!("monitor {index} tidak ditemukan"))?;
        let damage = conn.generate_id()?;
        conn.damage_create(damage, root, ReportLevel::NON_EMPTY)?.check()?;
        let (last, seg) = canvas(&conn, size_of(at));
        Ok((Gpu, Self { conn, root, index, at, last, seg, damage, dirty: true, moved: false, next: Instant::now() }))
    }

    pub fn size(&self) -> (u32, u32) { self.last.size }
    pub fn texture(&self) -> &Texture { &self.last }
    /// Letak monitor di seluruh layar, untuk memetakan mouse.
    pub fn desktop_rect(&self) -> Result<RECT> { Ok(self.at) }

    fn listen(&mut self) -> Result<()> {
        while let Some(e) = self.conn.poll_for_event().context("server X berhenti")? {
            match e {
                Event::DamageNotify(_) => self.dirty = true,
                Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => self.moved = true,
                _ => {}
            }
        }
        Ok(())
    }

    pub fn grab(&mut self, _: &Gpu, timeout: Duration) -> Result<Grab> {
        let end = Instant::now() + timeout;
        loop {
            self.listen()?;
            let now = Instant::now();
            if (self.dirty || self.moved) && now >= self.next { break; }
            if now >= end { return Ok(Grab::Same); }
            let until = if self.dirty || self.moved { self.next.min(end) } else { end };
            wait(&self.conn, until.saturating_duration_since(now));
        }
        self.next = Instant::now() + PACE;
        let mut resized = false;
        if std::mem::take(&mut self.moved) {
            // Kosong selama ganti resolusi: kabar berikutnya menyusul.
            if let Some(at) = monitors(&self.conn, self.root)?.get(self.index).copied().filter(|r| size_of(*r).0 > 1 && size_of(*r).1 > 1) { self.at = at; }
            if size_of(self.at) != self.last.size {
                let old = self.seg.take();
                (self.last, self.seg) = canvas(&self.conn, size_of(self.at));
                if let Some(s) = old { self.conn.shm_detach(s)?; }
                resized = true;
            }
        }
        // Dinolkan sebelum mengambil, supaya perubahan di antaranya dikabarkan lagi.
        self.conn.damage_subtract(self.damage, x11rb::NONE, x11rb::NONE)?;
        self.dirty = false;
        if let Err(e) = self.shoot() {
            // Normal sesaat selama ganti resolusi.
            tracing::debug!("tangkapan: {e:#}");
            (self.dirty, self.moved) = (true, true);
            self.next = Instant::now() + Duration::from_millis(50);
            if !resized { return Ok(Grab::Same); }
        }
        Ok(if resized { Grab::Resized } else { Grab::New })
    }

    fn shoot(&mut self) -> Result<()> {
        let (x, y, (w, h)) = (self.at.left as i16, self.at.top as i16, self.last.size);
        match self.seg {
            Some(s) => { self.conn.shm_get_image(self.root, x, y, w as u16, h as u16, !0, ImageFormat::Z_PIXMAP.into(), s, 0)?.reply()?; }
            None => {
                let px = self.conn.get_image(ImageFormat::Z_PIXMAP, self.root, x, y, w as u16, h as u16, !0)?.reply()?.data;
                anyhow::ensure!(px.len() == self.last.px.get().len(), "ukuran gambar salah");
                self.last.px.get_mut().copy_from_slice(&px);
            }
        }
        Ok(())
    }
}
