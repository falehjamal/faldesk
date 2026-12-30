//! Satu sesi mengendalikan PC lain: jaringan, jendela, dan penampil.
use crate::viewer::{self, Shared, Show, Status, Target};
use anyhow::{Result, anyhow};
use rf_media::window::{Bar, Tone, VideoSize, Window};
use rf_net::Node;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use tokio::sync::oneshot;

/// Berjalan sampai sesi berakhir. Jendela baru dibuka setelah benar-benar
/// tersambung; kegagalan sebelum itu langsung dikembalikan, tidak diulang.
/// `opened` mendapat tahu apakah login tersimpan di host.
pub async fn run(node: &Node, to: Target, title: String, opened: impl FnOnce(bool) + Send + 'static) -> Result<()> {
    let (keys, keys_rx) = tokio::sync::mpsc::unbounded_channel();
    let (show, frames) = mpsc::channel::<Show>();
    let (shared, bar) = (Shared::default(), Bar::new(&title));
    let window: Arc<OnceLock<Window>> = Default::default();
    let once = Mutex::new(Some((keys, frames, opened)));
    let (fail, failed) = oneshot::channel();
    let fail = Mutex::new(Some(fail));

    let (w, b, s) = (window.clone(), bar.clone(), shared.clone());
    let status = move |st: Status| {
        match st {
            Status::Connecting => {}
            Status::Connected { size, saved } => {
                if let Some((keys, frames, opened)) = once.lock().unwrap().take() {
                    let (w, b, s, title) = (w.clone(), b.clone(), s.clone(), title.clone());
                    let r = thread::Builder::new().name("jendela".into()).spawn(move || {
                        if let Err(e) = open(&title, size, b, w, keys, frames, s) { tracing::error!("jendela sesi: {e:#}"); }
                    });
                    if let Err(e) = r { tracing::error!("jendela sesi: {e}"); }
                    opened(saved);
                }
                b.set("Terhubung", Tone::Good);
            }
            Status::Access { input, .. } => b.set_view_only(!input),
            Status::Live { rtt, route } => b.set(&format!("{route}  {} ms", rtt.as_millis().max(1)), Tone::Good),
            Status::Lost(e) => {
                tracing::warn!("koneksi terputus: {e}");
                // `once` masih terisi berarti belum pernah tersambung.
                if once.lock().unwrap().is_some() { if let Some(f) = fail.lock().unwrap().take() { let _ = f.send(e); } }
                b.set("Terputus, menyambung ulang...", Tone::Warn);
            }
        }
        if let Some(w) = w.get() { w.refresh(); }
    };
    let r = tokio::select! {
        r = viewer::run(node, &to, show, shared, keys_rx, status) => r,
        Ok(e) = failed => Err(anyhow!(e)),
    };
    if let Some(w) = window.get() { w.close(); }
    r
}

type Keys = tokio::sync::mpsc::UnboundedSender<rf_proto::msg::Input>;

/// Jendela Win32 hidup di thread yang membuatnya, jadi thread ini miliknya.
#[cfg(windows)]
fn open(title: &str, size: (u32, u32), bar: Bar, slot: Arc<OnceLock<Window>>, keys: Keys, frames: mpsc::Receiver<Show>, shared: Shared) -> Result<()> {
    use rf_media::window;
    let video = VideoSize::default();
    video.set(size.0, size.1);
    let w = window::create(title, size, bar, video.clone(), move |i| { let _ = keys.send(i); })?;
    let _ = slot.set(w);
    let painter = thread::Builder::new().name("tampil".into()).spawn(move || {
        if let Err(e) = paint(w.video, frames, &shared, &video) { tracing::error!("tampilan berhenti: {e:#}"); w.close(); }
    })?;
    window::run();
    let _ = painter.join();
    Ok(())
}

#[cfg(windows)]
fn paint(hwnd: isize, rx: mpsc::Receiver<Show>, shared: &Shared, video: &VideoSize) -> Result<()> {
    use crate::paint::{Paint, decode_loop};
    rf_media::init_thread()?;
    let gpu = rf_media::gpu::Gpu::new(None)?;
    let mut out = rf_media::render::Presenter::new(&gpu, hwnd)?;
    decode_loop(&gpu, rx, shared, |gpu, size, p| {
        video.set(size.0, size.1);
        match p {
            Paint::New { pic, .. } => out.present(gpu, pic, size),
            Paint::Idle(pic) if out.stale() => out.present(gpu, pic, size),
            Paint::Idle(_) => Ok(()),
        }
    })
}

/// Jendela AppKit milik thread utama; thread ini hanya mengantar frame, sampai
/// jaringan berhenti mengirim.
#[cfg(target_os = "macos")]
fn open(title: &str, size: (u32, u32), bar: Bar, slot: Arc<OnceLock<Window>>, keys: Keys, frames: mpsc::Receiver<Show>, shared: Shared) -> Result<()> {
    let video = VideoSize::default();
    video.set(size.0, size.1);
    let w = Window::open(title, size, bar, video.clone(), move |i| { let _ = keys.send(i); })?;
    let _ = slot.set(w.clone());
    let mut need_key = true;
    for s in frames {
        match s {
            Show::Size(width, height) => { video.set(width, height); need_key = true; }
            Show::Frame(f) if need_key && !f.key => {}
            Show::Frame(f) => {
                need_key = w.show(&f.data, f.ts_us).inspect_err(|e| tracing::warn!("minta keyframe: {e:#}")).is_err();
                if need_key { shared.need_key.store(true, std::sync::atomic::Ordering::Relaxed); }
            }
        }
    }
    Ok(())
}
