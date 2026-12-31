//! Gambar layar yang dibagi antar proses di GPU yang sama, tanpa pernah lewat RAM.
use crate::capture::Grab;
use crate::gpu::Gpu;
use anyhow::{Context, Result, ensure};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIKeyedMutex, IDXGIResource1};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess, SetEvent, WaitForSingleObject};
use windows::core::{Interface, Owned, PCWSTR};

/// Pasangan pegangan: teksturnya, dan kabar bahwa isinya baru.
pub type Handles = [u64; 2];

/// Menunggu giliran memakai teksturnya. Yang ditinggal mati pemakainya tetap boleh dipakai.
fn take(m: &IDXGIKeyedMutex, ms: u32) -> bool {
    // Pembungkusnya menyamakan "terlalu lama" dengan berhasil, jadi kodenya dibaca sendiri.
    let r = unsafe { (Interface::vtable(m).AcquireSync)(Interface::as_raw(m), 0, ms) };
    r == S_OK || r.0 as u32 == WAIT_ABANDONED.0
}

pub struct Writer { tex: ID3D11Texture2D, turn: IDXGIKeyedMutex, file: Owned<HANDLE>, news: Owned<HANDLE>, pub size: (u32, u32) }

impl Writer {
    pub fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0, Height: size.1, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32, CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX).0 as u32,
        };
        unsafe {
            let mut tex = None;
            gpu.device.CreateTexture2D(&desc, None, Some(&mut tex))?;
            let tex: ID3D11Texture2D = tex.context("tekstur kosong")?;
            let file = Owned::new(tex.cast::<IDXGIResource1>()?.CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0, PCWSTR::null())?);
            Ok(Self { turn: tex.cast()?, tex, file, news: Owned::new(CreateEventW(None, false, false, None)?), size })
        }
    }

    /// Pegangan yang berlaku di proses `to`.
    pub fn hand(&self, to: HANDLE) -> Result<Handles> {
        let give = |h: HANDLE| -> Result<u64> {
            let mut there = HANDLE::default();
            unsafe { DuplicateHandle(GetCurrentProcess(), h, to, &mut there, 0, false, DUPLICATE_SAME_ACCESS)? };
            Ok(there.0 as u64)
        };
        Ok([give(*self.file)?, give(*self.news)?])
    }

    pub fn put(&self, gpu: &Gpu, src: &ID3D11Texture2D) -> Result<()> {
        ensure!(take(&self.turn, 500), "tekstur bersama sedang dipakai");
        unsafe {
            gpu.ctx.CopyResource(&self.tex, src);
            self.turn.ReleaseSync(0)?;
            gpu.ctx.Flush();
            Ok(SetEvent(*self.news)?)
        }
    }
}

pub struct Reader { tex: ID3D11Texture2D, turn: IDXGIKeyedMutex, news: Owned<HANDLE>, last: ID3D11Texture2D, pub size: (u32, u32) }

impl Reader {
    pub fn open(gpu: &Gpu, [tex, news]: Handles, size: (u32, u32)) -> Result<Self> {
        let own = |h: u64| unsafe { Owned::new(HANDLE(h as *mut _)) };
        let (file, news) = (own(tex), own(news));
        let tex: ID3D11Texture2D = unsafe { gpu.device.cast::<ID3D11Device1>()?.OpenSharedResource1(*file) }.context("membuka tekstur bersama")?;
        Ok(Self { turn: tex.cast()?, tex, news, last: gpu.texture(size.0, size.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET)?, size })
    }

    pub fn texture(&self) -> &ID3D11Texture2D { &self.last }

    pub fn grab(&self, gpu: &Gpu, timeout: Duration) -> Result<Grab> {
        if unsafe { WaitForSingleObject(*self.news, timeout.as_millis() as u32) } != WAIT_OBJECT_0 { return Ok(Grab::Same); }
        ensure!(take(&self.turn, 500), "tekstur bersama sedang dipakai");
        unsafe {
            gpu.ctx.CopyResource(&self.last, &self.tex);
            self.turn.ReleaseSync(0)?;
        }
        Ok(Grab::New)
    }
}
