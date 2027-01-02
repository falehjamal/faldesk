//! Satu sesi mengendalikan PC lain: jaringan, jendela, dan penampil.
use crate::clip;
use crate::files::{self, News};
use crate::viewer::{self, SHOW_QUEUE, Shared, Show, Status, Target};
use anyhow::{Result, anyhow};
use rf_media::window::{Act, Bar, Click, Lane, Tone, VideoSize, Window, Wish};
use rf_net::Node;
use rf_proto::msg::{Input, Mac};
use std::sync::{Arc, Mutex, OnceLock, atomic::Ordering::Relaxed, mpsc};
use std::thread;
use tokio::sync::oneshot;

/// Berjalan sampai sesi berakhir. Jendela baru dibuka setelah benar-benar
/// tersambung; kegagalan sebelum itu langsung dikembalikan, tidak diulang.
/// `opened` mendapat tahu apakah login tersimpan di host, dan `known` alamat
/// untuk membangunkannya nanti.
pub async fn run(node: &Node, to: Target, title: String, opened: impl FnOnce(bool) + Send + 'static, known: impl Fn(Vec<Mac>)) -> Result<()> {
    let (keys, mut keys_rx) = tokio::sync::mpsc::unbounded_channel();
    let (show, frames) = mpsc::sync_channel::<Show>(SHOW_QUEUE);
    let (shared, bar) = (Shared::default(), Bar::new(&title));
    let window: Arc<OnceLock<Window>> = Default::default();
    let (_files, click) = transfers(&shared, &bar, &window, keys.downgrade())?;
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
            Status::Access { input, files, dark, macs, rush, .. } => { b.set_access(input, files, dark); b.set_rush(rush.then(|| s.rush.load(Relaxed))); known(macs); }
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
        r = viewer::run(node, &to, show, shared, &mut keys_rx, status) => r,
        Ok(e) = failed => Err(anyhow!(e)),
    };
    if let Some(w) = window.get() { w.close(); }
    r
}

type Keys = tokio::sync::mpsc::UnboundedSender<Input>;

type OnClick = Box<dyn Fn(Click) + Send + Sync>;

/// Menjalankan transfer file dan clipboard selama sesi terbuka, dan menghubungkannya dengan jendelanya.
///
/// `keys` lemah, karena melepas pengirim input yang asli mengakhiri sesi.
fn transfers(shared: &Shared, bar: &Bar, window: &Arc<OnceLock<Window>>, keys: tokio::sync::mpsc::WeakUnboundedSender<Input>) -> Result<([rf_net::AbortOnDrop; 2], OnClick)> {
    let (wish, wishes) = tokio::sync::mpsc::unbounded_channel();
    let (knobs, place) = (Arc::<files::Knobs>::default(), Arc::new(Mutex::new(None)));
    let (b, w, p) = (bar.clone(), window.clone(), place.clone());
    let (rush, bar) = (shared.rush.clone(), bar.clone());
    let news = move |l, n: News| {
        if let News::Done { place: Some(at), .. } = &n { *p.lock().unwrap() = Some(at.clone()); }
        b.set_moving(l, n.shown());
        if let Some(w) = w.get() { w.refresh(); }
    };
    let task = tokio::spawn(files::run(shared.link.subscribe(), wishes, knobs.clone(), crate::store::downloads()?, news));
    let (front, used) = tokio::sync::watch::channel(false);
    let copies = tokio::spawn(clip::run(shared.link.subscribe(), used, Arc::new(clip::System)));
    let click = move |c| match c {
        Click::Front(on) => { front.send_replace(on); }
        Click::Wish(w) => { let _ = wish.send(w); }
        Click::Dark(on) => if let Some(k) = keys.upgrade() { let _ = k.send(Input::Dark(on)); },
        Click::Rush(on) => { rush.store(on, Relaxed); bar.set_rush(Some(on)); }
        // Yang diambil ada di PC ini; yang dikirim ada di sana.
        Click::Act(Lane::Get, Act::Show) => if let Some(p) = &*place.lock().unwrap() { files::reveal(p); },
        Click::Act(Lane::Send, Act::Show) => { let _ = wish.send(Wish::Reveal); }
        Click::Act(l, a) => knobs.turn(l, a),
    };
    Ok(([task, copies].map(rf_net::AbortOnDrop), Box::new(click)))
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

/// Jendela X11 hidup di thread ini, seperti jendela Win32.
#[cfg(target_os = "linux")]
fn open(title: &str, size: (u32, u32), bar: Bar, slot: Arc<OnceLock<Window>>, (keys, click): (Keys, OnClick), frames: mpsc::Receiver<Show>, shared: Shared) -> Result<()> {
    let video = VideoSize::default();
    video.set(size.0, size.1);
    let s = rf_media::window::create(title, size, bar, video.clone(), move |i| { let _ = keys.send(i); }, click)?;
    let w = s.window();
    let _ = slot.set(w.clone());
    let painter = thread::Builder::new().name("tampil".into()).spawn(move || {
        if let Err(e) = paint(w.video, frames, &shared, &video) { tracing::error!("tampilan berhenti: {e:#}"); w.close(); }
    })?;
    let r = s.run();
    let _ = painter.join();
    r
}

#[cfg(any(windows, soft))]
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
fn open(title: &str, size: (u32, u32), bar: Bar, slot: Arc<OnceLock<Window>>, (keys, click): (Keys, OnClick), frames: mpsc::Receiver<Show>, shared: Shared) -> Result<()> {
    let video = VideoSize::default();
    video.set(size.0, size.1);
    let w = Window::open(title, size, bar, video.clone(), move |i| { let _ = keys.send(i); }, click)?;
    let _ = slot.set(w.clone());
    let mut need_key = true;
    for s in frames {
        match s {
            Show::Size(width, height) => { video.set(width, height); need_key = true; }
            Show::Frame(f) if need_key && !f.key => {}
            Show::Frame(f) => {
                need_key = w.show(&f.data, f.ts_us).inspect_err(|e| tracing::warn!("minta keyframe: {e:#}")).is_err();
                if need_key { shared.need_key.store(true, Relaxed); }
            }
        }
    }
    Ok(())
}
