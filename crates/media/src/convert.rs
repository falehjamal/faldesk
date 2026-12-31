use crate::gpu::Gpu;
use anyhow::{Context, Result};
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction { RgbToYuv, YuvToRgb, /** Warnanya tetap, gambarnya diputar searah jarum jam. */ Turn(D3D11_VIDEO_PROCESSOR_ROTATION) }

/// Konversi warna dan penskalaan oleh unit video GPU, tanpa menyentuh CPU.
pub struct Converter {
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext1,
    list: ID3D11VideoProcessorEnumerator,
    vp: ID3D11VideoProcessor,
}

impl Converter {
    pub fn new(gpu: &Gpu, input: (u32, u32), output: (u32, u32), dir: Direction) -> Result<Self> {
        let vdev: ID3D11VideoDevice = gpu.device.cast()?;
        let vctx: ID3D11VideoContext1 = gpu.ctx.cast()?;
        let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate, InputWidth: input.0, InputHeight: input.1,
            OutputFrameRate: rate, OutputWidth: output.0, OutputHeight: output.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let (rgb, yuv) = (DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
        let (from, to) = match dir { Direction::RgbToYuv => (rgb, yuv), Direction::YuvToRgb => (yuv, rgb), Direction::Turn(_) => (rgb, rgb) };
        unsafe {
            let list = vdev.CreateVideoProcessorEnumerator(&desc)?;
            let vp = vdev.CreateVideoProcessor(&list, 0)?;
            vctx.VideoProcessorSetStreamColorSpace1(&vp, 0, from);
            vctx.VideoProcessorSetOutputColorSpace1(&vp, to);
            // Driver suka menambah denoise/penajaman sendiri yang merusak teks.
            vctx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
            if let Direction::Turn(by) = dir {
                let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
                list.GetVideoProcessorCaps(&mut caps)?;
                anyhow::ensure!(caps.FeatureCaps & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION.0 as u32 != 0, "GPU tidak bisa memutar gambar");
                vctx.VideoProcessorSetStreamRotation(&vp, 0, true, by);
            }
            Ok(Self { vdev, vctx, list, vp })
        }
    }

    /// Di luar `dst_rect` diisi hitam oleh GPU.
    pub fn run(&self, src: &ID3D11Texture2D, slice: u32, src_rect: RECT, dst: &ID3D11Texture2D, dst_rect: RECT) -> Result<()> {
        let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0, ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: slice } },
        };
        let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
        };
        let (mut iv, mut ov) = (None, None);
        unsafe {
            self.vdev.CreateVideoProcessorInputView(src, &self.list, &in_desc, Some(&mut iv))?;
            self.vdev.CreateVideoProcessorOutputView(dst, &self.list, &out_desc, Some(&mut ov))?;
            self.vctx.VideoProcessorSetStreamSourceRect(&self.vp, 0, true, Some(&src_rect));
            self.vctx.VideoProcessorSetStreamDestRect(&self.vp, 0, true, Some(&dst_rect));
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(iv), ..Default::default() };
            let r = self.vctx.VideoProcessorBlt(&self.vp, &ov.context("output view kosong")?, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            r.context("VideoProcessorBlt")
        }
    }
}

pub fn rect(w: u32, h: u32) -> RECT { RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 } }

pub fn letterbox(video: (u32, u32), window: (u32, u32)) -> RECT {
    let [left, top, right, bottom] = crate::bar::fit(video, window);
    RECT { left, top, right, bottom }
}
