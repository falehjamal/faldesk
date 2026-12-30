//! Satu sesi mengendalikan PC lain: jaringan, jendela, dan penampil.
use crate::viewer::{self, SHOW_QUEUE, Shared, Show, Status, Target};
use anyhow::{Result, anyhow};
use rf_media::window::{Bar, Tone, VideoSize, Window};
#[cfg(windows)]
use crate::files::{self, News, amount, percent};
#[cfg(windows)]
use rf_media::window::{Act, Click, Moving, Wish};
use rf_net::Node;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use tokio::sync::oneshot;

/// Berjalan sampai sesi berakhir. Jendela baru dibuka setelah benar-benar
/// tersambung; kegagalan sebelum itu langsung dikembalikan, tidak diulang.
/// `opened` mendapat tahu apakah login tersimpan di host.
pub async fn run(node: &Node, to: Target, title: String, opened: impl FnOnce(bool) + Send + 'static) -> Result<()> {
    let (keys, keys_rx) = tokio::sync::mpsc::unbounded_channel();
    let (show, frames) = mpsc::sync_channel::<Show>(SHOW_QUEUE);
    let (shared, bar) = (Shared::default(), Bar::new(&title));
    let window: Arc<OnceLock<Window>> = Default::default();
    #[cfg(windows)]
    let (_files, click) = transfers(&shared, &bar, &window)?;
    #[cfg(not(windows))]
    let click = ();
    let once = Mutex::new(Some((keys, frames, opened, click)));
    let (fail, failed) = oneshot::channel();
    let fail = Mutex::new(Some(fail));

    let (w, b, s) = (window.clone(), bar.clone(), shared.clone());
    let status = move |st: Status| {
        match st {
            Status::Connecting => {}
            Status::Connected { size, saved } => {
                if let Some((keys, frames, opened, click)) = once.lock().unwrap().take() {
                    let (w, b, s, title) = (w.clone(), b.clone(), s.clone(), title.clone());
                    let r = thread::Builder::new().name("jendela".into()).spawn(move || {
                        if let Err(e) = open(&title, size, b, w, (keys, click), frames, s) { tracing::error!("jendela sesi: {e:#}"); }
                    });
                    if let Err(e) = r { tracing::error!("jendela sesi: {e}"); }
                    opened(saved);
                }
                b.set("Terhubung", Tone::Good);
            }
            Status::Access { input, files, .. } => b.set_access(input, files),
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

#[cfg(windows)]
type OnClick = Box<dyn Fn(Click) + Send + Sync>;

/// Menjalankan transfer file selama sesi terbuka, dan menghubungkannya dengan bilah.
#[cfg(windows)]
fn transfers(shared: &Shared, bar: &Bar, window: &Arc<OnceLock<Window>>) -> Result<(rf_net::AbortOnDrop, OnClick)> {
    let (wish, wishes) = tokio::sync::mpsc::unbounded_channel();
    let (stop, place) = (Arc::new(tokio::sync::Notify::new()), Arc::new(Mutex::new(None)));
    let (b, w, p) = (bar.clone(), window.clone(), place.clone());
    let news = move |n: News| {
        if let News::Done { place, .. } = &n { p.lock().unwrap().clone_from(place); }
        b.set_moving(tell(n));
        if let Some(w) = w.get() { w.refresh(); }
    };
    let task = tokio::spawn(files::run(shared.link.subscribe(), wishes, stop.clone(), crate::store::downloads()?, news));
    let click = move |c| match c {
        Click::Wish(w) => { let _ = wish.send(w); }
        Click::Act(Act::Stop) => stop.notify_waiters(),
        // Yang diambil ada di PC ini; yang dikirim ada di sana.
        Click::Act(Act::Show) => match &*place.lock().unwrap() { Some(p) => files::reveal(p), None => { let _ = wish.send(Wish::Reveal); } },
    };
    Ok((rf_net::AbortOnDrop(task), Box::new(click)))
}

#[cfg(windows)]
fn tell(n: News) -> Option<Moving> {
    let (text, tone, part, act) = match n {
        News::Idle => return None,
        News::Choosing => ("Pilih di layar PC itu, lalu klik Kirim".into(), Tone::Good, None, Some(Act::Stop)),
        News::Moving { sending, name, done, total, speed, waiting } => {
            let mut t = format!("{} {name}, {}%", if sending { "Mengirim" } else { "Mengambil" }, percent(done, total));
            if speed > 0.0 { t += &format!(", {}/dtk", amount(speed)); }
            if waiting > 0 { t += &format!(", {waiting} lagi menunggu"); }
            (t, Tone::Good, Some(done as f32 / total.max(1) as f32), Some(Act::Stop))
        }
        News::Paused => ("Transfer dilanjutkan setelah tersambung".into(), Tone::Warn, None, Some(Act::Stop)),
        News::Done { what, skipped, place } => {
            let mut t = format!("{what} {}", if place.is_some() { "tersimpan di folder Downloads" } else { "terkirim ke folder Downloads" });
            if skipped > 0 { t += &format!(", {skipped} tidak bisa dibaca"); }
            (t, if skipped > 0 { Tone::Warn } else { Tone::Good }, None, Some(Act::Show))
        }
        News::Failed(e) => (e, Tone::Warn, None, None),
    };
    Some(Moving { text, tone, part, act })
}

/// Jendela Win32 hidup di thread yang membuatnya, jadi thread ini miliknya.
#[cfg(windows)]
fn open(title: &str, size: (u32, u32), bar: Bar, slot: Arc<OnceLock<Window>>, (keys, click): (Keys, OnClick), frames: mpsc::Receiver<Show>, shared: Shared) -> Result<()> {
    use rf_media::window;
    let video = VideoSize::default();
    video.set(size.0, size.1);
    let w = window::create(title, size, bar, video.clone(), move |i| { let _ = keys.send(i); }, click)?;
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
fn open(title: &str, size: (u32, u32), bar: Bar, slot: Arc<OnceLock<Window>>, (keys, _): (Keys, ()), frames: mpsc::Receiver<Show>, shared: Shared) -> Result<()> {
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
