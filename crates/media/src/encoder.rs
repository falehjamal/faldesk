use crate::gpu::Gpu;
use anyhow::{Context, Result, bail};
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface};

/// Fps yang dilaporkan ke encoder. Fps sebenarnya berubah-ubah, dan
/// [`Encoder::set_rate`] mengoreksi jatah bit per frame-nya.
const NOMINAL_FPS: u32 = 60;

pub struct Encoded { pub data: Vec<u8>, pub key: bool }

pub struct Encoder {
    mft: IMFTransform,
    /// Encoder GPU bekerja asinkron lewat event; encoder software tidak.
    events: Option<IMFMediaEventGenerator>,
    codec: ICodecAPI,
    need_input: u32,
    have_output: u32,
    rate: (u32, u32),
    pub hardware: bool,
    /// Encoder menerima QP per frame; bila tidak, ia mengatur bitrate sendiri.
    pub qp_control: bool,
}

impl Encoder {
    /// Mencoba setiap encoder GPU, lalu software bila semuanya gagal.
    pub fn new(gpu: &Gpu, size: (u32, u32), bps: u32) -> Result<Self> {
        for hardware in [true, false] {
            for act in find(MFT_CATEGORY_VIDEO_ENCODER, hardware, MFVideoFormat_NV12, MFVideoFormat_H264)? {
                match unsafe { Self::open(&act, gpu, size, bps, hardware) } {
                    Ok(e) => return Ok(e),
                    Err(e) => tracing::warn!("encoder dilewati (hardware={hardware}): {e:#}"),
                }
            }
        }
        bail!("tidak ada encoder H.264 yang bisa dipakai")
    }

    unsafe fn open(act: &IMFActivate, gpu: &Gpu, (w, h): (u32, u32), bps: u32, hardware: bool) -> Result<Self> {
        unsafe {
            let mft: IMFTransform = act.ActivateObject()?;
            if hardware {
                mft.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.manager.as_raw() as usize).context("D3D manager")?;
            }
            let codec: ICodecAPI = mft.cast()?;
            let mut e = Self {
                events: if hardware { Some(mft.cast()?) } else { None },
                mft, codec, need_input: 0, have_output: 0, rate: (0, 0), hardware, qp_control: false,
            };
            // Tidak semua driver mengenal semua opsi, jadi kegagalan di sini tidak fatal.
            e.qp_control = e.set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_Quality.0 as u32) && e.set_qp(32);
            if !e.qp_control { e.set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32); }
            e.set(&CODECAPI_AVEncH264CABACEnable, true);
            // Setelan cepat bawaan tidak menemukan banyak jarak gulir: gulir 6 piksel
            // menjadi 102 KB, bukan 4 KB. Tingkat 100 hampir tak lebih baik tapi lebih lambat.
            e.set(&CODECAPI_AVEncCommonQualityVsSpeed, 67u32);
            e.set(&CODECAPI_AVLowLatencyMode, true);
            e.set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0u32);
            // Keyframe hanya bila diminta: keyframe berkala adalah lonjakan bandwidth.
            e.set(&CODECAPI_AVEncMPVGOPSize, 100_000u32);

            let out = video_type(MFVideoFormat_H264, w, h)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bps)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            e.mft.SetOutputType(0, &out, 0).context("tipe output")?;
            e.mft.SetInputType(0, &video_type(MFVideoFormat_NV12, w, h)?, 0).context("tipe input")?;
            e.set_rate(bps, NOMINAL_FPS);
            e.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            e.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(e)
        }
    }

    fn set(&self, key: &GUID, value: impl Into<VARIANT>) -> bool {
        let r = unsafe { self.codec.SetValue(key, &value.into()) };
        if let Err(e) = &r { tracing::debug!("opsi encoder {key:?} ditolak: {e}"); }
        r.is_ok()
    }

    /// Encoder membagi bit rata per detik nominal. Pada fps rendah jatah tiap
    /// frame harus dinaikkan, kalau tidak teks justru buram.
    pub fn set_rate(&mut self, bps: u32, fps: u32) {
        if self.rate == (bps, fps) { return; }
        self.rate = (bps, fps);
        let scaled = (bps as u64 * NOMINAL_FPS as u64 / fps.max(1) as u64).min(100_000_000) as u32;
        self.set(&CODECAPI_AVEncCommonMeanBitRate, scaled);
        self.set(&CODECAPI_AVEncCommonMaxBitRate, scaled.saturating_mul(2));
    }

    /// 0 terbaik, 51 terburuk.
    pub fn set_qp(&mut self, qp: u32) -> bool { self.set(&CODECAPI_AVEncVideoEncodeQP, qp as u64) }

    /// Biasanya satu masuk satu keluar; kosong bila encoder masih menahan frame.
    pub fn encode(&mut self, nv12: &ID3D11Texture2D, ts_us: u64, key: bool) -> Result<Vec<Encoded>> {
        if key { self.set(&CODECAPI_AVEncVideoForceKeyFrame, 1u32); }
        let mut out = vec![];
        unsafe {
            let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, nv12, 0, false)?;
            buf.SetCurrentLength(buf.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(ts_us as i64 * 10)?;
            sample.SetSampleDuration(10_000_000 / NOMINAL_FPS as i64)?;
            if self.events.is_some() {
                self.wait(Duration::from_millis(500), |e| e.need_input > 0)?;
                if self.need_input == 0 { bail!("encoder macet"); }
                self.need_input -= 1;
            }
            self.mft.ProcessInput(0, &sample, 0).context("ProcessInput")?;
            if self.events.is_some() {
                let end = Instant::now() + Duration::from_millis(100);
                while out.is_empty() && Instant::now() < end {
                    self.wait(end.saturating_duration_since(Instant::now()), |e| e.have_output > 0)?;
                    while self.have_output > 0 {
                        self.have_output -= 1;
                        out.extend(self.pull()?);
                    }
                }
            } else {
                while let Some(e) = self.pull()? { out.push(e); }
            }
        }
        Ok(out)
    }

    fn wait(&mut self, limit: Duration, done: impl Fn(&Self) -> bool) -> Result<()> {
        let Some(events) = self.events.clone() else { return Ok(()) };
        let end = Instant::now() + limit;
        loop {
            match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(ev) => {
                    let kind = unsafe { ev.GetType()? } as i32;
                    if kind == METransformNeedInput.0 { self.need_input += 1; }
                    if kind == METransformHaveOutput.0 { self.have_output += 1; }
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                    if done(self) || Instant::now() >= end { return Ok(()); }
                    std::thread::sleep(Duration::from_micros(300));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    unsafe fn pull(&mut self) -> Result<Option<Encoded>> {
        let Some(sample) = (unsafe { pull_sample(&self.mft, MFVideoFormat_H264, self.events.is_some())? }) else { return Ok(None) };
        let data = unsafe {
            let buf = sample.ConvertToContiguousBuffer()?;
            let (mut p, mut len) = (std::ptr::null_mut(), 0);
            buf.Lock(&mut p, None, Some(&mut len))?;
            let data = std::slice::from_raw_parts(p, len as usize).to_vec();
            buf.Unlock()?;
            data
        };
        Ok(Some(Encoded { key: has_idr(&data), data }))
    }
}

/// Encoder GPU menahan memorinya sampai dimatikan; melepasnya saja tidak cukup.
impl Drop for Encoder {
    fn drop(&mut self) {
        if let Ok(s) = self.mft.cast::<IMFShutdown>() { unsafe { let _ = s.Shutdown(); } }
    }
}

/// Dibaca dari bitstream karena penanda dari driver tidak selalu ada.
fn has_idr(data: &[u8]) -> bool { data.windows(4).any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1f == 5) }

fn video_type(sub: GUID, w: u32, h: u32) -> Result<IMFMediaType> {
    let pair = |a: u32, b: u32| (a as u64) << 32 | b as u64;
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(NOMINAL_FPS, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(t)
    }
}

pub(crate) fn find(category: GUID, hardware: bool, input: GUID, output: GUID) -> Result<Vec<IMFActivate>> {
    let info = |sub| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: sub };
    let kind = if hardware { MFT_ENUM_FLAG_HARDWARE } else { MFT_ENUM_FLAG_SYNCMFT };
    let (mut list, mut n) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0u32);
    unsafe {
        MFTEnumEx(category, kind | MFT_ENUM_FLAG_SORTANDFILTER, Some(&info(input)), Some(&info(output)), &mut list, &mut n)?;
        if list.is_null() { return Ok(vec![]); }
        let found = (0..n as usize).filter_map(|i| list.add(i).read()).collect();
        CoTaskMemFree(Some(list as *const _));
        Ok(found)
    }
}

/// Satu `ProcessOutput`, termasuk menyetujui perubahan format dari MFT.
/// MFT asinkron hanya boleh ditarik sekali per event, jadi setelah format
/// berubah hasilnya kosong dan pemanggil menunggu event berikutnya.
pub(crate) unsafe fn pull_sample(mft: &IMFTransform, sub: GUID, is_async: bool) -> Result<Option<IMFSample>> {
    unsafe {
        for _ in 0..3 {
            let info = mft.GetOutputStreamInfo(0)?;
            let own = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
            let sample = if info.dwFlags & own != 0 { None } else {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1))?)?;
                Some(s)
            };
            let mut buf = MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(sample), ..Default::default() };
            let mut status = 0;
            let r = mft.ProcessOutput(0, std::slice::from_mut(&mut buf), &mut status);
            let sample = ManuallyDrop::take(&mut buf.pSample);
            ManuallyDrop::drop(&mut buf.pEvents);
            match r {
                Ok(()) => return Ok(sample),
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    choose_output(mft, sub)?;
                    if is_async { return Ok(None); }
                }
                Err(e) => return Err(e).context("ProcessOutput"),
            }
        }
        bail!("format output terus berubah")
    }
}

pub(crate) unsafe fn choose_output(mft: &IMFTransform, sub: GUID) -> Result<()> {
    unsafe {
        for i in 0.. {
            let t = mft.GetOutputAvailableType(0, i).context("format output tidak tersedia")?;
            if t.GetGUID(&MF_MT_SUBTYPE)? == sub { return Ok(mft.SetOutputType(0, &t, 0)?); }
        }
    }
    unreachable!()
}
