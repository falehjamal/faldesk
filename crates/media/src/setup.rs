//! Persiapan proses dan thread di Windows.
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_NOSOCKET, MFStartup};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};

pub use windows::Win32::Foundation::RECT;
pub use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET as RENDER_TARGET, ID3D11Texture2D as Texture};
pub use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM as BGRA, DXGI_FORMAT_NV12 as NV12};

/// Sekali di awal program: koordinat dalam piksel asli.
pub fn init_process() { unsafe { let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2); } }

/// Timer 1 ms selama nilai ini hidup. Timer bawaan Windows (~15 ms) terlalu
/// kasar untuk mengatur laju kirim, tapi yang halus boros baterai, jadi hanya
/// dipakai selama ada sesi.
pub struct FineTimer(());

impl FineTimer { pub fn start() -> Self { unsafe { timeBeginPeriod(1) }; Self(()) } }
impl Drop for FineTimer { fn drop(&mut self) { unsafe { timeEndPeriod(1) }; } }

/// Menyiapkan COM dan Media Foundation; aman dipanggil berulang kali.
pub fn init_thread() -> anyhow::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)?;
    }
    Ok(())
}
