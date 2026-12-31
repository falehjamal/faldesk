use crate::awake::light_up;
use crate::gpu::Gpu;
use anyhow::{Context, Result, bail};
use std::time::Duration;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grab {
    New,
    Same,
    /// Ukuran layar berubah: encoder harus dibuat ulang.
    Resized,
}

pub struct Capture {
    output: IDXGIOutput1,
    dup: Option<IDXGIOutputDuplication>,
    last: ID3D11Texture2D,
    size: (u32, u32),
}

impl Capture {
    /// Membuka monitor ke-`index`, dengan GPU yang memiliki monitor itu.
    pub fn open(index: usize) -> Result<(Gpu, Self)> {
        // Selama layarnya padam, Windows tidak memberi gambar apa pun.
        light_up();
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let outputs = (0..).map_while(|a| factory.EnumAdapters1(a).ok())
                .flat_map(|a| (0..).map_while(move |o| a.EnumOutputs(o).ok().map(|o| (a.clone(), o))));
            let (adapter, output) = outputs.into_iter().nth(index).with_context(|| format!("monitor {index} tidak ditemukan"))?;
            let gpu = Gpu::new(Some(&adapter))?;
            let r = output.GetDesc()?.DesktopCoordinates;
            let size = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
            let last = gpu.texture(size.0, size.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET)?;
            Ok((gpu, Self { output: output.cast()?, dup: None, last, size }))
        }
    }

    pub fn size(&self) -> (u32, u32) { self.size }

    /// Isi layar terakhir. Tetap tersedia saat layar diam, untuk keyframe ulang.
    pub fn texture(&self) -> &ID3D11Texture2D { &self.last }

    /// Letak monitor di desktop virtual, untuk memetakan mouse.
    pub fn desktop_rect(&self) -> Result<RECT> { Ok(unsafe { self.output.GetDesc()? }.DesktopCoordinates) }

    pub fn grab(&mut self, gpu: &Gpu, timeout: Duration) -> Result<Grab> {
        let Some(dup) = self.dup.clone() else {
            match unsafe { self.output.DuplicateOutput(&gpu.device) } {
                Ok(d) => self.dup = Some(d),
                // Normal selama UAC, layar kunci, atau ganti resolusi: coba lagi nanti.
                Err(e) => { tracing::debug!("capture belum tersedia: {e}"); std::thread::sleep(timeout.max(Duration::from_millis(50))); }
            }
            return Ok(Grab::Same);
        };
        let (mut info, mut res) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
        match unsafe { dup.AcquireNextFrame(timeout.as_millis() as u32, &mut info, &mut res) } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Grab::Same),
            Err(e) if e.code() == DXGI_ERROR_DEVICE_REMOVED || e.code() == DXGI_ERROR_DEVICE_RESET => bail!("GPU direset: {e}"),
            Err(e) => { tracing::debug!("capture dibuka ulang: {e}"); self.dup = None; return Ok(Grab::Same); }
        }
        let result = self.keep(gpu, &info, res);
        // Gagal melepas berarti akses hilang; grab berikutnya membuka ulang.
        if unsafe { dup.ReleaseFrame() }.is_err() { self.dup = None; }
        result
    }

    fn keep(&mut self, gpu: &Gpu, info: &DXGI_OUTDUPL_FRAME_INFO, res: Option<IDXGIResource>) -> Result<Grab> {
        tracing::trace!(present = info.LastPresentTime, frames = info.AccumulatedFrames, meta = info.TotalMetadataBufferSize, "tangkap");
        // LastPresentTime nol berarti gambarnya tidak berubah, misalnya hanya
        // kursor yang bergerak. Pada tangkapan pertama artinya gambarnya belum
        // ada: isinya hitam, dan yang asli menyusul di tangkapan berikutnya.
        if info.LastPresentTime == 0 { return Ok(Grab::Same); }
        let tex: ID3D11Texture2D = res.context("frame kosong")?.cast()?;
        let mut d = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut d) };
        let resized = (d.Width, d.Height) != self.size;
        if resized {
            self.last = gpu.texture(d.Width, d.Height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET)?;
            self.size = (d.Width, d.Height);
        }
        unsafe { gpu.ctx.CopyResource(&self.last, &tex) };
        Ok(if resized { Grab::Resized } else { Grab::New })
    }
}
