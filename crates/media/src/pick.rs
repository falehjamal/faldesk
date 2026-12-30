//! Pemilih file bawaan Windows.
use anyhow::Result;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, w};

#[derive(Default)]
struct State { thread: u32, done: Option<Vec<PathBuf>>, waker: Option<Waker>, dropped: bool }

/// Hasil pilihan; kosong bila ditutup. Melepasnya menutup dialognya.
pub struct Choice(Arc<Mutex<State>>);

impl Future for Choice {
    type Output = Vec<PathBuf>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context) -> Poll<Self::Output> {
        let mut s = self.0.lock().unwrap();
        s.waker = Some(cx.waker().clone());
        s.done.take().map_or(Poll::Pending, Poll::Ready)
    }
}

impl Drop for Choice {
    fn drop(&mut self) {
        let mut s = self.0.lock().unwrap();
        s.dropped = true;
        if s.thread != 0 { unsafe { let _ = EnumThreadWindows(s.thread, Some(close), LPARAM(0)); } }
    }
}

unsafe extern "system" fn close(w: HWND, _: LPARAM) -> BOOL { unsafe { let _ = PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0)); } BOOL(1) }

/// `owner`: jendela yang ditutupi dialognya. Tanpa itu dialognya selalu di atas,
/// karena FalDesk di PC yang dikendalikan biasanya tidak sedang di depan.
pub fn choose(owner: Option<isize>, folder: bool, title: &str) -> Choice {
    let (state, title) = (Arc::new(Mutex::new(State::default())), HSTRING::from(title));
    let s = state.clone();
    std::thread::spawn(move || {
        let r = unsafe { show(owner, folder, &title, &s) }.unwrap_or_else(|e| { tracing::debug!("pemilih file: {e:#}"); vec![] });
        let mut s = s.lock().unwrap();
        (s.thread, s.done) = (0, Some(r));
        if let Some(w) = s.waker.take() { w.wake(); }
    });
    Choice(state)
}

/// Seperti [`choose`], untuk pemanggil yang tidak bisa menunggu.
pub fn choose_then(owner: isize, folder: bool, title: &'static str, then: impl FnOnce(Vec<PathBuf>) + Send + 'static) {
    std::thread::spawn(move || match unsafe { show(Some(owner), folder, &title.into(), &Mutex::default()) } {
        Ok(p) if !p.is_empty() => then(p),
        r => tracing::debug!("pemilih file: {r:?}"),
    });
}

unsafe fn show(owner: Option<isize>, folder: bool, title: &HSTRING, state: &Mutex<State>) -> Result<Vec<PathBuf>> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let kind = if folder { FOS_PICKFOLDERS } else { FOS_FILEMUSTEXIST };
        d.SetOptions(d.GetOptions()? | kind | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM | FOS_DONTADDTORECENT)?;
        d.SetTitle(title)?;
        d.SetOkButtonLabel(w!("Kirim"))?;
        let above = match owner {
            Some(o) => HWND(o as *mut _),
            None => {
                let (x, y) = (GetSystemMetrics(SM_CXSCREEN) / 2, GetSystemMetrics(SM_CYSCREEN) / 2);
                let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("STATIC"), title, WS_POPUP, x, y, 0, 0, None, None, None, None)?;
                let _ = ShowWindow(h, SW_SHOW);
                let _ = SetForegroundWindow(h);
                h
            }
        };
        {
            let mut s = state.lock().unwrap();
            if s.dropped { return Ok(vec![]); }
            s.thread = GetCurrentThreadId();
        }
        let shown = d.Show(Some(above));
        if owner.is_none() { let _ = DestroyWindow(above); }
        // Ditutup tanpa memilih juga berarti galat.
        shown?;
        let list = d.GetResults()?;
        (0..list.GetCount()?).map(|i| {
            let name = list.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(name.to_hstring().to_os_string());
            CoTaskMemFree(Some(name.0 as *const _));
            Ok(path)
        }).collect()
    }
}
