//! Decoder H.264 di CPU (OpenH264).
use crate::color::Yuv;
use crate::gpu::Gpu;
use anyhow::{Context, Result, ensure};
use openh264_sys2::*;
use std::ptr;
use std::sync::Arc;

/// Hasil decode. Buffernya dipakai lagi setelah tidak ada yang memegangnya.
pub struct Picture(pub(crate) Arc<Yuv>);

pub struct Decoder { at: *mut ISVCDecoder, pool: Vec<Arc<Yuv>> }
// SAFETY: OpenH264 tidak terikat ke thread yang membuatnya, dan `Decoder` tidak bisa dibagi.
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn new(_: &Gpu) -> Result<Self> {
        // SAFETY: `at` diisi oleh pembuatnya, dan dilepas di `drop` apa pun hasil langkah berikutnya.
        unsafe {
            let mut at = ptr::null_mut();
            ensure!(source::APILoader.WelsCreateDecoder(&mut at) == 0 && !at.is_null(), "decoder tidak bisa dibuat");
            let d = Self { at, pool: vec![] };
            let mut quiet = WELS_LOG_QUIET;
            (**at).SetOption.context("decoder rusak")?(at, DECODER_OPTION_TRACE_LEVEL, (&raw mut quiet).cast());
            let p = SDecodingParam { sVideoProperty: SVideoProperty { size: size_of::<SVideoProperty>() as u32, eVideoBsType: VIDEO_BITSTREAM_AVC }, eEcActiveIdc: ERROR_CON_DISABLE, ..Default::default() };
            ensure!((**at).Initialize.context("decoder rusak")?(at, &p) == 0, "decoder tidak bisa dimulai");
            Ok(d)
        }
    }

    pub fn decode(&mut self, data: &[u8], _: u64) -> Result<Vec<Picture>> {
        let (mut planes, mut info) = ([ptr::null_mut::<u8>(); 3], SBufferInfo::default());
        // SAFETY: `data` hidup selama pemanggilan. Bidang gambarnya milik decoder dan sah
        // sampai pemanggilan berikutnya; ukurannya dibaca dari jawaban yang sama.
        unsafe {
            let v = &**self.at;
            let r = v.DecodeFrameNoDelay.context("decoder rusak")?(self.at, data.as_ptr(), data.len() as i32, planes.as_mut_ptr(), &mut info);
            ensure!(r == 0, "decode: {r:#x}");
            if info.iBufferStatus != 1 {
                // Profil High boleh menahan gambar untuk diurutkan, padahal FalDesk tidak pernah mengubah urutannya.
                let r = v.FlushFrame.context("decoder rusak")?(self.at, planes.as_mut_ptr(), &mut info);
                ensure!(r == 0, "decode: {r:#x}");
            }
            if info.iBufferStatus != 1 || planes.iter().any(|p| p.is_null()) { return Ok(vec![]); }
            let b = info.UsrData.sSystemBuffer;
            let (w, h) = (b.iWidth as usize, b.iHeight as usize);
            ensure!(w > 1 && h > 1 && w <= 8192 && h <= 8192 && w % 2 == 0 && h % 2 == 0, "ukuran gambar {w}x{h}");
            let free = self.pool.iter().position(|p| Arc::strong_count(p) == 1);
            let mut pic = free.map_or_else(Arc::default, |n| self.pool.swap_remove(n));
            if let Some(to) = Arc::get_mut(&mut pic) {
                to.fit((w as u32, h as u32));
                let copy = |from: *const u8, stride: i32, to: &mut [u8], w: usize| for (n, to) in to.chunks_exact_mut(w).enumerate() { to.copy_from_slice(std::slice::from_raw_parts(from.add(n * stride as usize), w)); };
                copy(planes[0], b.iStride[0], &mut to.y, w);
                copy(planes[1], b.iStride[1], &mut to.u, w / 2);
                copy(planes[2], b.iStride[1], &mut to.v, w / 2);
            }
            if self.pool.len() < 3 { self.pool.push(pic.clone()); }
            Ok(vec![Picture(pic)])
        }
    }
}

impl Drop for Decoder {
    // SAFETY: `at` masih hidup, dan tidak dipakai lagi setelah ini.
    fn drop(&mut self) { unsafe { if let Some(f) = (**self.at).Uninitialize { f(self.at); } source::APILoader.WelsDestroyDecoder(self.at); } }
}
