//! Decode dan tampil di Windows dan Linux; di macOS keduanya dikerjakan jendelanya sendiri.
use crate::viewer::{Shared, Show};
use anyhow::Result;
use rf_media::decoder::{Decoder, Picture};
use rf_media::gpu::Gpu;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

pub enum Paint<'a> { New { pic: &'a Picture, ts_us: u64 }, Idle(&'a Picture) }

/// Decode di thread ini. Bila tertinggal, semua frame didekode tapi hanya yang
/// terbaru ditampilkan. Selesai saat pengirim `rx` ditutup.
pub fn decode_loop(gpu: &Gpu, rx: Receiver<Show>, shared: &Shared, mut paint: impl FnMut(&Gpu, (u32, u32), Paint) -> Result<()>) -> Result<()> {
    let mut size = (0, 0);
    let (mut dec, mut last) = (None::<Decoder>, None::<Picture>);
    let mut need_key = true;
    loop {
        let first = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(s) => s,
            Err(RecvTimeoutError::Timeout) => { if let Some(p) = &last { paint(gpu, size, Paint::Idle(p))?; } continue; }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let mut fresh = None;
        for s in std::iter::once(first).chain(rx.try_iter()) {
            match s {
                Show::Size(w, h) => { last = None; fresh = None; dec = Some(Decoder::new(gpu)?); size = (w, h); need_key = true; }
                Show::Frame(f) if need_key && !f.key => {}
                Show::Frame(f) => {
                    let Some(d) = &mut dec else { continue };
                    match d.decode(&f.data, f.ts_us) {
                        Ok(pics) => { need_key = false; if let Some(p) = pics.into_iter().last() { last = Some(p); fresh = Some(f.ts_us); } }
                        Err(e) => {
                            tracing::warn!("decode gagal, minta keyframe: {e:#}");
                            dec = Some(Decoder::new(gpu)?);
                            need_key = true;
                            shared.need_key.store(true, Relaxed);
                        }
                    }
                }
            }
        }
        if let (Some(pic), Some(ts_us)) = (&last, fresh) { paint(gpu, size, Paint::New { pic, ts_us })?; }
    }
}
