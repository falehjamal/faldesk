//! Persiapan proses dan thread di Windows.
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_NOSOCKET, MFStartup};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

pub use windows::Win32::Foundation::RECT;
pub use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET as RENDER_TARGET, ID3D11Texture2D as Texture};
pub use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM as BGRA, DXGI_FORMAT_NV12 as NV12};

/// Sekali di awal program: koordinat dalam piksel asli.
pub fn init_process() { crate::dpi::aware(); }

/// Menyiapkan COM dan Media Foundation; aman dipanggil berulang kali.
pub fn init_thread() -> anyhow::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)?;
    }
    Ok(())
}
