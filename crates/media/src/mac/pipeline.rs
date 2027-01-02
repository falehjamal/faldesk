//! Encoder H.264 VideoToolbox. Laju dan kualitasnya diatur encoder, dalam mode
//! latensi rendah bila Mac-nya punya.
use crate::gpu::{Gpu, Texture};
use crate::h264;
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::*;
use objc2_core_media::*;
use objc2_core_video::*;
use objc2_video_toolbox::*;
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Lama penajaman setelah layar diam.
const SHARPEN: Duration = Duration::from_secs(3);

pub struct Encoded { pub data: Vec<u8>, pub key: bool }

/// Hasil encoder, yang datang dari thread milik VideoToolbox.
#[derive(Default)]
struct Sink(Mutex<Vec<Result<Encoded>>>);

/// Dari gambar layar menjadi frame H.264 yang ukurannya sesuai jaringan.
pub struct Pipeline { session: CFRetained<VTCompressionSession>, sink: Box<Sink>, size: (u32, u32), rate: (u32, u32), moved: Instant, quick: bool }

fn ok(status: i32, what: &str) -> Result<()> { ensure!(status == 0, "{what}: {status}"); Ok(()) }

fn yes() -> &'static CFBoolean {
    // SAFETY: konstanta sistem yang selalu ada.
    unsafe { kCFBooleanTrue }.expect("kCFBooleanTrue")
}

fn open((w, h): (u32, u32), quick: bool, sink: &Sink) -> Result<CFRetained<VTCompressionSession>> {
    let mut out: *mut VTCompressionSession = ptr::null_mut();
    // SAFETY: konstantanya ada sejak macOS 11.3. `sink` hidup lebih lama dari
    // sesinya, karena `Pipeline::drop` mengakhiri sesinya lebih dulu.
    unsafe {
        let (gpu, fast) = (kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder, kVTVideoEncoderSpecification_EnableLowLatencyRateControl);
        let spec = if quick { CFDictionary::from_slices(&[gpu, fast], &[yes(), yes()]) } else { CFDictionary::from_slices(&[gpu], &[yes()]) };
        ok(VTCompressionSession::create(None, w as i32, h as i32, kCMVideoCodecType_H264, Some(spec.as_opaque()), None, None, Some(finished), ptr::from_ref(sink).cast_mut().cast(), NonNull::from(&mut out)), "encoder video")?;
        Ok(CFRetained::from_raw(NonNull::new(out).context("encoder video kosong")?))
    }
}

unsafe extern "C-unwind" fn finished(sink: *mut c_void, _: *mut c_void, status: i32, _: VTEncodeInfoFlags, sample: *mut CMSampleBuffer) {
    // SAFETY: `sink` diberikan `open`; `sample` sah selama pemanggilan ini, dan
    // kosong bila encoder melewatkan gambarnya demi laju.
    let (sink, sample) = unsafe { (&*sink.cast::<Sink>(), sample.as_ref()) };
    let r = match (ok(status, "encode"), sample) { (Err(e), _) => Err(e), (_, None) => return, (_, Some(s)) => read(s) };
    if let Ok(mut all) = sink.0.lock() { all.push(r); }
}

/// Menyusun ulang ke bentuk yang dikirim host Windows: Annex B, dengan SPS dan PPS di keyframe.
fn read(s: &CMSampleBuffer) -> Result<Encoded> {
    // SAFETY: semua penunjuk hidup selama fungsi ini, dan panjangnya berasal dari
    // pemilik datanya.
    unsafe {
        let block = s.data_buffer().context("frame tanpa isi")?;
        let mut body = vec![0u8; block.data_length()];
        ok(block.copy_data_bytes(0, body.len(), NonNull::from(&mut body[..]).cast()), "menyalin frame")?;
        let list = s.sample_attachments_array(false).filter(|l| l.count() > 0);
        let dict = list.as_ref().and_then(|l| l.value_at_index(0).cast::<CFDictionary>().as_ref());
        let depends = dict.map_or(ptr::null(), |d| d.value(ptr::from_ref(kCMSampleAttachmentKey_NotSync).cast())).cast::<CFBoolean>();
        let key = !depends.as_ref().is_some_and(|b| b.as_bool());
        let mut sets = vec![];
        if key {
            let f = s.format_description().context("frame tanpa format")?;
            for n in 0..2 {
                let (mut at, mut len) = (ptr::null(), 0);
                ok(CMVideoFormatDescriptionGetH264ParameterSetAtIndex(&f, n, &mut at, &mut len, ptr::null_mut(), ptr::null_mut()), "parameter video")?;
                sets.push(std::slice::from_raw_parts(at, len));
            }
        }
        Ok(Encoded { data: h264::join(&sets, &body).context("frame rusak")?, key })
    }
}

impl Pipeline {
    pub fn new(_: &Gpu, (w, h): (u32, u32), bps: u32) -> Result<Self> {
        let (size, sink) = ((w & !1, h & !1), Box::<Sink>::default());
        // Mac lama tidak punya mode latensi rendah.
        let (session, quick) = match open(size, true, &sink) { Ok(s) => (s, true), Err(e) => { tracing::info!("tanpa mode latensi rendah: {e:#}"); (open(size, false, &sink)?, false) } };
        let mut p = Self { session, sink, size, rate: (0, 0), moved: Instant::now(), quick };
        // SAFETY: konstanta VideoToolbox yang ada di semua versi macOS yang didukung.
        unsafe {
            p.set(kVTCompressionPropertyKey_RealTime, yes());
            p.set(kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse.context("kCFBooleanFalse")?);
            p.set(kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_High_AutoLevel);
            // Keyframe hanya saat diminta viewer.
            p.set(kVTCompressionPropertyKey_MaxKeyFrameInterval, &CFNumber::new_i32(i32::MAX));
            p.set(kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2);
            p.set(kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2);
            p.set(kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
        }
        p.set_rate(bps, rf_proto::rate::fps_for(bps));
        // SAFETY: hanya menyiapkan; tanpa ini frame pertamanya yang menanggung.
        unsafe { p.session.prepare_to_encode_frames() };
        Ok(p)
    }

    /// Encoder yang tidak mengenal satu pengaturan tetap dipakai.
    fn set(&self, key: &CFString, value: &CFType) {
        // SAFETY: jenis nilainya sesuai dengan yang diminta tiap kunci.
        let r = unsafe { VTSessionSetProperty(&self.session, key, Some(value)) };
        if r != 0 { tracing::debug!("encoder menolak {key}: {r}"); }
    }

    fn set_rate(&mut self, bps: u32, fps: u32) {
        if self.rate == (bps, fps) { return; }
        self.rate = (bps, fps);
        // SAFETY: konstanta VideoToolbox yang ada di semua versi macOS yang didukung.
        unsafe {
            self.set(kVTCompressionPropertyKey_AverageBitRate, &CFNumber::new_i32(bps as i32));
            self.set(kVTCompressionPropertyKey_ExpectedFrameRate, &CFNumber::new_i32(fps as i32));
            // Paling banyak satu setengah kali jatahnya dalam satu detik. Mode latensi rendah sudah menjaganya sendiri.
            if !self.quick { self.set(kVTCompressionPropertyKey_DataRateLimits, &CFArray::from_retained_objects(&[CFNumber::new_i32((bps / 16 * 3) as i32), CFNumber::new_i32(1)])); }
        }
    }

    pub fn size(&self) -> (u32, u32) { self.size }
    pub fn describe(&self) -> String { format!("VideoToolbox{}", if self.quick { ", latensi rendah" } else { "" }) }
    pub fn fps(&self, bps: u32) -> u32 { rf_proto::rate::fps_for(bps) }

    /// Tidak ada lagi detail yang perlu ditambahkan untuk layar yang diam.
    pub fn sharp(&self) -> bool { self.moved.elapsed() > SHARPEN }

    pub fn encode(&mut self, src: &Texture, ts_us: u64, key: bool, bps: u32, fps: u32, moving: bool) -> Result<Vec<Encoded>> {
        if moving || key { self.moved = Instant::now(); }
        self.set_rate(bps, fps);
        // SAFETY: gambarnya dipegang encoder selama dibutuhkan, dan `CompleteFrames`
        // menunggu sampai hasilnya tiba di `sink`.
        unsafe {
            let force = key.then(|| CFDictionary::from_slices(&[kVTEncodeFrameOptionKey_ForceKeyFrame], &[yes()]));
            ok(self.session.encode_frame(&src.0, CMTime::new(ts_us as i64, 1_000_000), kCMTimeInvalid, force.as_ref().map(|f| f.as_opaque()), ptr::null_mut(), ptr::null_mut()), "encode")?;
            ok(self.session.complete_frames(kCMTimeInvalid), "encode")?;
        }
        std::mem::take(&mut *self.sink.0.lock().unwrap()).into_iter().collect()
    }
}

impl Drop for Pipeline {
    // SAFETY: setelah ini `finished` tidak dipanggil lagi, jadi `sink` aman dilepas.
    fn drop(&mut self) { unsafe { self.session.invalidate() } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{SIZE, page, psnr, view};
    use crate::window::{describe, sample};

    type Shown = Mutex<Vec<u8>>;

    unsafe extern "C-unwind" fn decoded(out: *mut c_void, _: *mut c_void, status: i32, _: VTDecodeInfoFlags, image: *mut CVImageBuffer, _: CMTime, _: CMTime) {
        assert_eq!(status, 0, "decode");
        // SAFETY: `out` milik tes, dan gambarnya sah selama pemanggilan ini.
        unsafe {
            let (out, image) = (&*out.cast::<Shown>(), image.as_ref().expect("gambar kosong"));
            assert_eq!(CVPixelBufferLockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly), 0);
            let (at, stride, row) = (CVPixelBufferGetBaseAddress(image).cast::<u8>(), CVPixelBufferGetBytesPerRow(image), SIZE.0 as usize * 4);
            *out.lock().unwrap() = (0..SIZE.1 as usize).flat_map(|y| std::slice::from_raw_parts(at.add(y * stride), row).iter().copied()).collect();
            CVPixelBufferUnlockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly);
        }
    }

    fn decoder(format: &CMFormatDescription, out: &Shown) -> CFRetained<VTDecompressionSession> {
        let record = VTDecompressionOutputCallbackRecord { decompressionOutputCallback: Some(decoded), decompressionOutputRefCon: ptr::from_ref(out).cast_mut().cast() };
        let mut made: *mut VTDecompressionSession = ptr::null_mut();
        // SAFETY: `out` hidup lebih lama dari sesinya di tes ini.
        unsafe {
            let want = CFDictionary::from_slices(&[kCVPixelBufferPixelFormatTypeKey], &[&*CFNumber::new_i32(kCVPixelFormatType_32BGRA as i32)]);
            ok(VTDecompressionSession::create(None, format, None, Some(want.as_opaque()), &record, NonNull::from(&mut made)), "decoder").unwrap();
            CFRetained::from_raw(NonNull::new(made).unwrap())
        }
    }

    /// Jatahnya turun di tengah guliran, seperti saat file didahulukan. Encoder boleh melewatkan
    /// gambar, tapi layarnya tidak boleh berhenti di laju yang dipakai host saat itu.
    #[test]
    fn the_picture_keeps_moving_after_the_rate_falls() {
        let tall = page(SIZE.1 * 3);
        let (mut p, mut ts, mut came) = (Pipeline::new(&Gpu, SIZE, 4_000_000).unwrap(), 0u64, vec![]);
        for bps in [4_000_000u32, 1_500_000, 1_000_000, 500_000, 250_000] {
            let fps = p.fps(bps);
            let (mut n, mut all, mut most) = (0, 0, 0);
            for _ in 0..fps * 3 {
                // Bolak-balik, 360 piksel per detik.
                let at = (ts * 360 / 1_000_000) as u32 % (SIZE.1 * 4);
                let src = crate::gpu::upload_gray(SIZE, view(&tall, at.min(SIZE.1 * 4 - at))).unwrap();
                for e in p.encode(&src, ts, ts == 0, bps, fps, true).unwrap() { (n, all, most) = (n + 1, all + e.data.len(), most.max(e.data.len())); }
                ts += 1_000_000 / fps as u64;
            }
            println!("{n} gambar dari {} di {} kbps, rata-rata {} kbps, terbesar {} KB", fps * 3, bps / 1000, all * 8 / 3000, most / 1000);
            came.push((bps, n));
        }
        assert!(came.iter().all(|(bps, n)| *bps < 1_000_000 || *n > 15), "layar berhenti: {came:?}");
    }

    /// Digulir dua detik di 8 Mbps lalu diam: tiap gambar harus bisa dibaca
    /// viewer, hanya yang pertama keyframe, dan akhirnya tajam.
    #[test]
    fn what_the_encoder_sends_is_sharp_after_decoding() {
        let mut p = Pipeline::new(&Gpu, SIZE, 8_000_000).unwrap();
        println!("{}", p.describe());
        let tall = page(SIZE.1 * 2);
        let (mut known, mut dec, out) = (h264::Parameters::default(), None, Shown::default());
        let (mut sizes, mut worst, mut last, mut slowest) = (vec![], 99f64, 0.0, Duration::ZERO);
        for n in 0..240u32 {
            let px = view(&tall, n.min(120) * 6);
            let src = crate::gpu::upload_gray(SIZE, px).unwrap();
            let t = Instant::now();
            let all = p.encode(&src, n as u64 * 16_667, n == 0, 8_000_000, 60, n <= 120).unwrap();
            slowest = slowest.max(t.elapsed());
            assert!(n > 0 || all.len() == 1, "keyframe pertama tidak keluar");
            for e in all {
                assert_eq!(e.key, n == 0, "keyframe tanpa diminta di gambar {n}");
                let f = h264::split(&e.data);
                assert_eq!(f.sps.is_some() && f.pps.is_some(), e.key);
                if known.update(&f) { println!("SPS {:02x?}", known.sps); dec = Some((describe(&known).unwrap(), decoder(&describe(&known).unwrap(), &out))); }
                let (format, d) = dec.as_ref().unwrap();
                // SAFETY: tanpa penanda asinkron, `decoded` selesai sebelum ini kembali.
                unsafe { ok(d.decode_frame(&sample(&f.body, format, n as u64 * 16_667).unwrap(), VTDecodeFrameFlags(0), ptr::null_mut(), ptr::null_mut()), "decode").unwrap(); }
                last = psnr(px, &out.lock().unwrap());
                if n > 10 { worst = worst.min(last); }
                sizes.push(e.data.len());
            }
        }
        if let Some((_, d)) = &dec { unsafe { d.invalidate() }; }
        println!("{} gambar, pertama {} KB, seluruhnya {} KB, terburuk {worst:.1} dB, akhir {last:.1} dB, encode terlama {slowest:?}", sizes.len(), sizes[0] / 1000, sizes.iter().sum::<usize>() / 1000);
        assert!(sizes.len() > 200, "encoder melewatkan terlalu banyak gambar");
        assert!(last > 35.0, "tidak pernah tajam: {last:.1} dB");
    }
}
