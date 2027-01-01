//! Menampilkan hasil decode di jendela X11.
use crate::decoder::Picture;
use crate::gpu::{Gpu, Pixels};
use crate::view::View;
use crate::window::put;
use crate::x11::{Shared, connect};
use anyhow::{Context, Result};
use std::cell::Cell;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Koneksinya sendiri, karena gambarnya dibuat di thread lain daripada jendelanya.
pub struct Presenter { conn: RustConnection, window: u32, gc: u32, depth: u8, view: View, shared: Option<(Shared, (u32, u32))>, direct: bool, room: Cell<(u32, u32)>, torn: Cell<bool> }

impl Presenter {
    pub fn new(_: &Gpu, window: isize) -> Result<Self> {
        let ((conn, screen), window) = (connect()?, window as u32);
        conn.change_window_attributes(window, &ChangeWindowAttributesAux::new().event_mask(EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY))?.check()?;
        let gc = conn.generate_id()?;
        conn.create_gc(gc, window, &CreateGCAux::new())?;
        let g = conn.get_geometry(window)?.reply()?;
        Ok(Self { conn, window, gc, depth: screen.root_depth, view: View::default(), shared: None, direct: true, room: Cell::new((g.width as u32, g.height as u32)), torn: Cell::new(false) })
    }

    fn listen(&self) {
        while let Ok(Some(e)) = self.conn.poll_for_event() {
            match e {
                Event::ConfigureNotify(c) => self.room.set((c.width as u32, c.height as u32)),
                Event::Expose(_) => self.torn.set(true),
                _ => {}
            }
        }
    }

    /// Jendelanya berubah ukuran, atau isinya terhapus, sejak gambar terakhir.
    pub fn stale(&self) -> bool { self.listen(); self.torn.get() || self.room.get() != self.view.size }

    pub fn present(&mut self, _: &Gpu, pic: &Picture, _: (u32, u32)) -> Result<()> {
        self.listen();
        self.torn.set(false);
        let size = self.room.get();
        self.view.draw(pic, size);
        if self.direct && self.shared.as_ref().is_none_or(|s| s.1 != size) {
            if let Some((old, _)) = self.shared.take() { self.conn.shm_detach(old.seg)?; }
            self.shared = Shared::new(&self.conn, self.view.px.len()).inspect_err(|e| tracing::warn!("{e:#}")).ok().map(|s| (s, size));
            self.direct = self.shared.is_some();
        }
        let (w, h) = (size.0 as u16, size.1 as u16);
        let Some((s, _)) = &mut self.shared else { return put(&self.conn, self.window, self.gc, (w, h), &self.view.px) };
        s.get_mut().copy_from_slice(&self.view.px);
        self.conn.shm_put_image(self.window, self.gc, w, h, 0, 0, w, h, 0, 0, self.depth, ImageFormat::Z_PIXMAP.into(), false, s.seg, 0)?;
        // Memorinya baru boleh ditulisi lagi setelah server selesai membacanya.
        self.conn.sync().context("server X berhenti")
    }
}
