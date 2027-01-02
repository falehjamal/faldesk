//! Encoder H.264 di CPU (OpenH264). Kualitasnya dipilih per frame, sama seperti di GPU.
use crate::color::{Yuv, to_yuv};
use crate::gpu::{Gpu, Texture};
use anyhow::{Context, Result, ensure};
use openh264_sys2::*;
use rf_proto::quality::{Quality, retry};
use std::ptr;
use std::time::Instant;

/// Bagian waktu yang boleh dipakai encoder. Di CPU yang lambat fps yang mengalah, supaya
/// komputernya sendiri tetap bisa dipakai.
const SHARE: f64 = 0.6;

pub struct Encoded { pub data: Vec<u8>, pub key: bool }

struct Encoder { at: *mut ISVCEncoder, set: Box<SEncParamExt> }

impl Encoder {
    fn new((w, h): (u32, u32)) -> Result<Self> {
        // SAFETY: `at` diisi oleh pembuatnya, dan dilepas di `drop` apa pun hasil langkah berikutnya.
        unsafe {
            let mut at = ptr::null_mut();
            ensure!(source::APILoader.WelsCreateSVCEncoder(&mut at) == 0 && !at.is_null(), "encoder tidak bisa dibuat");
            let mut e = Self { at, set: Box::default() };
            let v = &**at;
            let mut quiet = WELS_LOG_QUIET;
            v.SetOption.context("encoder rusak")?(at, ENCODER_OPTION_TRACE_LEVEL, (&raw mut quiet).cast());
            let s = &mut *e.set;
            ensure!(v.GetDefaultParams.context("encoder rusak")?(at, s) == 0, "encoder tidak menjawab");
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 4);
            (s.iUsageType, s.iRCMode) = (SCREEN_CONTENT_REAL_TIME, RC_OFF_MODE);
            (s.iPicWidth, s.iPicHeight, s.fMaxFrameRate) = (w as i32, h as i32, 60.0);
            (s.iTemporalLayerNum, s.iSpatialLayerNum, s.uiIntraPeriod) = (1, 1, 0);
            (s.iComplexityMode, s.iEntropyCodingModeFlag, s.iMultipleThreadIdc) = (MEDIUM_COMPLEXITY, 1, threads as u16);
            (s.bEnableFrameSkip, s.bEnableAdaptiveQuant, s.bEnableBackgroundDetection, s.bEnableLongTermReference, s.bEnableDenoise) = (false, false, false, false, false);
            // Inilah yang mengenali guliran.
            s.bEnableSceneChangeDetect = true;
            s.eSpsPpsIdStrategy = CONSTANT_ID;
            let l = &mut s.sSpatialLayers[0];
            (l.iVideoWidth, l.iVideoHeight, l.fFrameRate, l.iDLayerQp, l.uiProfileIdc) = (w as i32, h as i32, 60.0, 32, PRO_HIGH);
            (l.sSliceArgument.uiSliceMode, l.sSliceArgument.uiSliceNum) = (SM_FIXEDSLCNUM_SLICE, threads as u32);
            // Warnanya ditulis di videonya: BT.709 rentang terbatas.
            (l.bVideoSignalTypePresent, l.bColorDescriptionPresent, l.bFullRange, l.uiVideoFormat) = (true, true, false, 5);
            (l.uiColorPrimaries, l.uiTransferCharacteristics, l.uiColorMatrix) = (1, 1, 1);
            ensure!(v.InitializeExt.context("encoder rusak")?(at, s) == 0, "encoder menolak {w}x{h}");
            Ok(e)
        }
    }

    fn encode(&mut self, pic: &Yuv, ts_us: u64, qp: u32, key: bool) -> Result<Vec<Encoded>> {
        // SAFETY: encoder hanya membaca `pic`, dan hasilnya disalin sebelum pemanggilan berikutnya.
        unsafe {
            let v = &**self.at;
            if self.set.sSpatialLayers[0].iDLayerQp != qp as i32 {
                self.set.sSpatialLayers[0].iDLayerQp = qp as i32;
                let r = v.SetOption.context("encoder rusak")?(self.at, ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut *self.set).cast());
                ensure!(r == 0, "encoder menolak QP {qp}: {r}");
            }
            if key { v.ForceIntraFrame.context("encoder rusak")?(self.at, true); }
            let (w, h) = (pic.size.0 as i32, pic.size.1 as i32);
            let src = SSourcePicture {
                iColorFormat: videoFormatI420, iStride: [w, w / 2, w / 2, 0], iPicWidth: w, iPicHeight: h, uiTimeStamp: (ts_us / 1000) as i64,
                pData: [pic.y.as_ptr().cast_mut(), pic.u.as_ptr().cast_mut(), pic.v.as_ptr().cast_mut(), ptr::null_mut()], ..Default::default()
            };
            let mut out = SFrameBSInfo::default();
            let r = v.EncodeFrame.context("encoder rusak")?(self.at, &src, &mut out);
            ensure!(r == 0, "encode: {r}");
            if out.eFrameType == videoFrameTypeSkip || out.eFrameType == videoFrameTypeInvalid { return Ok(vec![]); }
            let mut data = Vec::with_capacity(out.iFrameSizeInBytes.max(0) as usize);
            for l in &out.sLayerInfo[..out.iLayerNum.max(0) as usize] {
                let len: i32 = (0..l.iNalCount.max(0) as usize).map(|n| *l.pNalLengthInByte.add(n)).sum();
                data.extend_from_slice(std::slice::from_raw_parts(l.pBsBuf, len as usize));
            }
            Ok(vec![Encoded { key: out.eFrameType == videoFrameTypeIDR, data }])
        }
    }
}

impl Drop for Encoder {
    // SAFETY: `at` masih hidup, dan tidak dipakai lagi setelah ini.
    fn drop(&mut self) { unsafe { if let Some(f) = (**self.at).Uninitialize { f(self.at); } source::APILoader.WelsDestroySVCEncoder(self.at); } }
}

/// Dari gambar layar menjadi frame H.264 yang ukurannya sesuai jaringan.
pub struct Pipeline { enc: Encoder, pic: Yuv, quality: Quality, /** Berapa kali layar yang sama sudah ditajamkan. */ still: usize, /** Lama mengerjakan satu frame, dalam detik. */ cost: f64 }

impl Pipeline {
    pub fn new(_: &Gpu, (w, h): (u32, u32), _: u32) -> Result<Self> {
        // Warna 4:2:0 butuh ukuran genap.
        let size = (w & !1, h & !1);
        let mut pic = Yuv::default();
        pic.fit(size);
        Ok(Self { enc: Encoder::new(size)?, pic, quality: Quality::default(), still: 0, cost: 0.0 })
    }

    pub fn size(&self) -> (u32, u32) { self.pic.size }
    pub fn describe(&self) -> String { "CPU, kualitas diatur per frame".into() }
    pub fn fps(&self, bps: u32) -> u32 { self.quality.fps(bps).min((SHARE / self.cost.max(0.001)) as u32).max(3) }
    /// Tidak ada lagi detail yang perlu ditambahkan untuk layar yang diam.
    pub fn sharp(&self) -> bool { self.quality.sharp() }

    pub fn encode(&mut self, src: &Texture, ts_us: u64, key: bool, bps: u32, fps: u32, moving: bool) -> Result<Vec<Encoded>> {
        let (began, moving) = (Instant::now(), moving || key);
        // Layar yang diam tidak berubah, jadi warnanya tidak perlu dihitung lagi.
        if moving { self.still = 0; to_yuv(src.px.get(), src.size.0 as usize * 4, &mut self.pic); } else { self.still += 1; nudge(&mut self.pic, self.still); }
        let mut qp = self.quality.next(moving);
        let mut out = self.enc.encode(&self.pic, ts_us, qp, key)?;
        for _ in 0..3 {
            let Some(higher) = retry(qp, size_of_all(&out), bps) else { break };
            // Encoder sudah memakai frame yang dibuang ini sebagai acuan, jadi penggantinya harus keyframe.
            qp = higher;
            out = self.enc.encode(&self.pic, ts_us, qp, true)?;
        }
        let bytes = size_of_all(&out);
        tracing::trace!(qp, key, bytes, "frame");
        if !out.is_empty() { self.quality.observe(qp, bytes, bps, fps, moving); }
        let took = began.elapsed().as_secs_f64();
        self.cost = if self.cost == 0.0 { took } else { self.cost * 0.9 + took * 0.1 };
        Ok(out)
    }
}

/// Mengubah satu titik warna di tiap blok sebesar satu tingkat, yang tidak terlihat.
///
/// OpenH264 melewati blok yang isinya sama persis dengan frame sebelumnya, walau blok itu
/// masih buram dan QP-nya sudah diturunkan. Tanpa ini layar yang diam tidak pernah menajam.
/// Kecerahannya tidak disentuh, karena dari situ guliran dikenali. `turn` memilih titik yang
/// lain tiap kali, supaya gambarnya tidak pernah kembali sama dengan acuan yang lebih lama.
fn nudge(pic: &mut Yuv, turn: usize) {
    let w = pic.size.0 as usize / 2;
    let (x, y) = (turn % 8, turn / 8 % 8);
    for line in pic.u.chunks_exact_mut(w).skip(y).step_by(8) { for p in line.iter_mut().skip(x).step_by(8) { *p ^= 1; } }
}

fn size_of_all(frames: &[Encoded]) -> usize { frames.iter().map(|e| e.data.len()).sum() }
