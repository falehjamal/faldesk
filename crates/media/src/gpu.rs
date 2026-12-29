use anyhow::{Context, Result};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIAdapter1};
use windows::Win32::Media::MediaFoundation::*;
use windows::core::Interface;

#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub manager: IMFDXGIDeviceManager,
}

impl Gpu {
    /// `None` memakai GPU default. Host harus memakai GPU pemilik layarnya.
    pub fn new(adapter: Option<&IDXGIAdapter1>) -> Result<Self> {
        let adapter: Option<IDXGIAdapter> = adapter.map(|a| a.cast()).transpose()?;
        let kind = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
        let (mut device, mut ctx) = (None, None);
        unsafe {
            D3D11CreateDevice(
                adapter.as_ref(), kind, HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION,
                Some(&mut device), None, Some(&mut ctx),
            ).context("GPU tidak mendukung D3D11 video")?;
            let device: ID3D11Device = device.context("device D3D11 kosong")?;
            // Encoder dan decoder memakai device ini dari thread miliknya sendiri.
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.context("device manager kosong")?;
            manager.ResetDevice(&device, token)?;
            Ok(Self { device, ctx: ctx.context("context D3D11 kosong")?, manager })
        }
    }

    pub fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, bind: D3D11_BIND_FLAG) -> Result<ID3D11Texture2D> {
        self.create(w, h, format, bind.0 as u32, D3D11_USAGE_DEFAULT, 0, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn create(&self, w: u32, h: u32, format: DXGI_FORMAT, bind: u32, usage: D3D11_USAGE, cpu: u32,
              init: Option<&D3D11_SUBRESOURCE_DATA>) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage, BindFlags: bind, CPUAccessFlags: cpu, MiscFlags: 0,
        };
        let mut t = None;
        unsafe { self.device.CreateTexture2D(&desc, init.map(|i| i as *const _), Some(&mut t))? };
        t.context("tekstur kosong")
    }

    /// Tekstur dari piksel BGRA rapat; dipakai pengujian.
    pub fn upload_bgra(&self, w: u32, h: u32, px: &[u8]) -> Result<ID3D11Texture2D> {
        anyhow::ensure!(px.len() == (w * h * 4) as usize, "ukuran piksel salah");
        let init = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr().cast(), SysMemPitch: w * 4, SysMemSlicePitch: 0 };
        self.create(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET.0 as u32, D3D11_USAGE_DEFAULT, 0, Some(&init))
    }

    /// Menyalin tekstur BGRA ke memori; lambat, hanya untuk pengujian.
    pub fn read_bgra(&self, src: &ID3D11Texture2D, w: u32, h: u32) -> Result<Vec<u8>> {
        let staging = self.create(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, 0, D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ.0 as u32, None)?;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        unsafe {
            self.ctx.CopyResource(&staging, src);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            for y in 0..h as usize {
                let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                out.extend_from_slice(std::slice::from_raw_parts(row, w as usize * 4));
            }
            self.ctx.Unmap(&staging, 0);
        }
        Ok(out)
    }
}
