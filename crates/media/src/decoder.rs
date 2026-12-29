use crate::encoder::{choose_output, find, pull_sample};
use crate::gpu::Gpu;
use anyhow::{Context, Result};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::Interface;

/// Hasil decode di GPU. `_sample` menahan tekstur agar tidak dipakai ulang decoder.
pub struct Picture { pub texture: ID3D11Texture2D, pub slice: u32, _sample: IMFSample }

pub struct Decoder { mft: IMFTransform }

impl Decoder {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let act = find(MFT_CATEGORY_VIDEO_DECODER, false, MFVideoFormat_H264, MFVideoFormat_NV12)?;
        let act = act.first().context("tidak ada decoder H.264")?;
        unsafe {
            let mft: IMFTransform = act.ActivateObject()?;
            // Tanpa ini decoder menahan beberapa frame untuk pengurutan ulang.
            mft.GetAttributes()?.SetUINT32(&MF_LOW_LATENCY, 1)?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.manager.as_raw() as usize).context("decoder tanpa D3D11")?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            mft.SetInputType(0, &t, 0)?;
            choose_output(&mft, MFVideoFormat_NV12)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self { mft })
        }
    }

    pub fn decode(&mut self, data: &[u8], ts_us: u64) -> Result<Vec<Picture>> {
        let mut out = vec![];
        unsafe {
            let buf = MFCreateMemoryBuffer(data.len() as u32)?;
            let mut p = std::ptr::null_mut();
            buf.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            buf.Unlock()?;
            buf.SetCurrentLength(data.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(ts_us as i64 * 10)?;
            self.mft.ProcessInput(0, &sample, 0).context("decoder ProcessInput")?;
            while let Some(s) = pull_sample(&self.mft, MFVideoFormat_NV12, false)? {
                let dxgi: IMFDXGIBuffer = s.GetBufferByIndex(0)?.cast().context("decoder tidak memakai GPU")?;
                let mut raw = std::ptr::null_mut();
                dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
                out.push(Picture { texture: ID3D11Texture2D::from_raw(raw), slice: dxgi.GetSubresourceIndex()?, _sample: s });
            }
        }
        Ok(out)
    }
}
