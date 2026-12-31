use crate::awake::light_up;
use crate::convert::{Converter, Direction, rect};
use crate::gpu::Gpu;
use anyhow::{Context, Result, bail};
use std::time::Duration;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_MODE_ROTATION_ROTATE90};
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
    /// Putaran monitornya; Windows memberi gambarnya sebelum diputar.
    turn: D3D11_VIDEO_PROCESSOR_ROTATION,
    /// Yang menegakkannya, dan ukuran gambar sebelum diputar.
    turner: Option<(Converter, (u32, u32))>,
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
            Ok((gpu, Self { output: output.cast()?, dup: None, last, size, turn: D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY, turner: None }))
        }
    }

    pub fn size(&self) -> (u32, u32) { self.size }

    /// Sedang tidak bisa menangkap, misalnya karena layarnya terkunci.
    pub fn blocked(&self) -> bool { self.dup.is_none() }

    /// Isi layar terakhir. Tetap tersedia saat layar diam, untuk keyframe ulang.
    pub fn texture(&self) -> &ID3D11Texture2D { &self.last }

    /// Letak monitor di desktop virtual, untuk memetakan mouse.
    pub fn desktop_rect(&self) -> Result<RECT> { Ok(unsafe { self.output.GetDesc()? }.DesktopCoordinates) }

    pub fn grab(&mut self, gpu: &Gpu, timeout: Duration) -> Result<Grab> {
        let Some(dup) = self.dup.clone() else {
            match unsafe { self.output.DuplicateOutput(&gpu.device) } {
                Ok(d) => { (self.turn, self.turner) = (turn_of(&d), None); self.dup = Some(d); }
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
        let from = (d.Width, d.Height);
        let size = self.prepare(gpu, from);
        let resized = size != self.size;
        if resized {
            self.last = gpu.texture(size.0, size.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET)?;
            self.size = size;
        }
        match &self.turner {
            Some((t, _)) => t.run(&tex, 0, rect(from.0, from.1), &self.last, rect(size.0, size.1))?,
            None => unsafe { gpu.ctx.CopyResource(&self.last, &tex) },
        }
        Ok(if resized { Grab::Resized } else { Grab::New })
    }

    /// Menyiapkan pemutar gambar bila monitornya diputar, dan memberi ukuran
    /// tegaknya. Bila GPU tidak bisa, gambarnya tetap dikirim, hanya miring.
    fn prepare(&mut self, gpu: &Gpu, from: (u32, u32)) -> (u32, u32) {
        let to = match self.turn {
            D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY => return from,
            D3D11_VIDEO_PROCESSOR_ROTATION_180 => from,
            _ => (from.1, from.0),
        };
        if self.turner.as_ref().is_some_and(|t| t.1 == from) { return to; }
        match Converter::new(gpu, from, to, Direction::Turn(self.turn)) {
            Ok(c) => { self.turner = Some((c, from)); to }
            Err(e) => { tracing::warn!("monitor diputar: {e:#}"); (self.turn, self.turner) = (D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY, None); from }
        }
    }
}

fn turn_of(dup: &IDXGIOutputDuplication) -> D3D11_VIDEO_PROCESSOR_ROTATION {
    match unsafe { dup.GetDesc() }.Rotation {
        DXGI_MODE_ROTATION_ROTATE90 => D3D11_VIDEO_PROCESSOR_ROTATION_90,
        DXGI_MODE_ROTATION_ROTATE180 => D3D11_VIDEO_PROCESSOR_ROTATION_180,
        DXGI_MODE_ROTATION_ROTATE270 => D3D11_VIDEO_PROCESSOR_ROTATION_270,
        _ => D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
    }
}
