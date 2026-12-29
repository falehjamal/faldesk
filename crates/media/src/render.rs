use crate::convert::{Converter, Direction, letterbox, rect};
use crate::decoder::Picture;
use crate::gpu::Gpu;
use anyhow::Result;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::Interface;

/// Menampilkan hasil decode langsung dari GPU ke jendela.
pub struct Presenter { hwnd: HWND, swap: IDXGISwapChain1, size: (u32, u32), conv: Option<((u32, u32), Converter)> }

impl Presenter {
    /// `hwnd` berupa angka karena handle jendela dibuat di thread lain.
    pub fn new(gpu: &Gpu, hwnd: isize) -> Result<Self> {
        let hwnd = HWND(hwnd as *mut _);
        let size = client_size(hwnd)?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0, Height: size.1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT, BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH, SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE, ..Default::default()
        };
        unsafe {
            let dev: IDXGIDevice1 = gpu.device.cast()?;
            // Default 3 frame antrean berarti sampai 50 ms delay tambahan.
            dev.SetMaximumFrameLatency(1)?;
            let factory: IDXGIFactory2 = dev.GetAdapter()?.GetParent()?;
            let swap = factory.CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)?;
            // Alt+Enter milik host, bukan pintasan DXGI.
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            Ok(Self { hwnd, swap, size, conv: None })
        }
    }

    /// Jendela berubah ukuran sejak gambar terakhir.
    pub fn stale(&self) -> bool { client_size(self.hwnd).is_ok_and(|s| s != self.size) }

    pub fn present(&mut self, gpu: &Gpu, pic: &Picture, video: (u32, u32)) -> Result<()> {
        let now = client_size(self.hwnd)?;
        unsafe {
            if now != self.size {
                self.swap.ResizeBuffers(0, now.0, now.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                (self.size, self.conv) = (now, None);
            }
            if self.conv.as_ref().is_none_or(|(v, _)| *v != video) {
                self.conv = Some((video, Converter::new(gpu, video, now, Direction::YuvToRgb)?));
            }
            let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
            if let Some((_, c)) = &self.conv {
                c.run(&pic.texture, pic.slice, rect(video.0, video.1), &back, letterbox(video, now))?;
            }
            self.swap.Present(0, DXGI_PRESENT(0)).ok()?;
        }
        Ok(())
    }
}

fn client_size(hwnd: HWND) -> Result<(u32, u32)> {
    let mut r = RECT::default();
    unsafe { GetClientRect(hwnd, &mut r)? };
    // Saat diminimalkan ukurannya nol, yang tidak diterima swapchain.
    Ok(((r.right - r.left).max(8) as u32, (r.bottom - r.top).max(8) as u32))
}
