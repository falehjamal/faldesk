//! Jendela sesi di macOS. `AVSampleBufferDisplayLayer` mendekode H.264 di GPU
//! dan menampilkannya sekaligus; kendali jendela memakai yang bawaan macOS.
//!
//! AppKit hanya boleh disentuh dari thread utama, jadi jendela disimpan di sana
//! dan pihak lain memegang nomornya saja.
use crate::bar::{RUSH, to_host};
pub use crate::bar::{Act, Bar, Click, LANES, Lane, Moving, Tone, VideoSize, Wish, offers, summary};
use crate::h264;
use crate::keys::{COMMAND, CONTROL, Keyboard, Wheel};
use anyhow::{Context, Result, ensure};
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_av_foundation::{AVLayerVideoGravityResizeAspect, AVQueuedSampleBufferRenderingStatus, AVSampleBufferDisplayLayer};
use objc2_core_foundation::{CFMutableDictionary, CFRetained, kCFBooleanTrue};
use objc2_core_media::*;
use objc2_foundation::{NSArray, NSNotification, NSPoint, NSRect, NSSize, NSString, NSURL};
use rf_proto::msg::{Button, Input};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// Satu proses per aplikasi sudah dijaga macOS.
pub fn first_instance(_: &str, _: bool) -> bool { true }

pub fn alert(title: &str, text: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return tracing::error!("{title}: {text}") };
    let a = NSAlert::new(mtm);
    a.setMessageText(&NSString::from_str(title));
    a.setInformativeText(&NSString::from_str(text));
    a.runModal();
}

fn confirm(mtm: MainThreadMarker, title: &str, text: &str, yes: &str) -> bool {
    let a = NSAlert::new(mtm);
    a.setMessageText(&NSString::from_str(title));
    a.setInformativeText(&NSString::from_str(text));
    for t in [yes, "Batal"] { a.addButtonWithTitle(&NSString::from_str(t)); }
    a.runModal() == NSAlertFirstButtonReturn
}

/// Klik yang bukan input untuk PC tujuan.
type OnClick = Arc<dyn Fn(Click) + Send + Sync>;

struct Live { window: Retained<NSWindow>, bar: Bar, view: Retained<View>, /** Tombol File di bilah judul. */ file: Retained<NSTitlebarAccessoryViewController>, /** Sedang menerima file yang diseret. */ drops: Cell<bool>, _delegate: Retained<Delegate> }

impl Live {
    fn refresh(&self) {
        self.window.setSubtitle(&subtitle(&self.bar));
        // Tawaran dari sana dijawab lewat tombol ini, juga bila hanya boleh melihat.
        let (files, news) = { let i = self.bar.0.lock().unwrap(); (i.files, i.dark.is_some() || i.moving.iter().any(|m| m.is_some())) };
        self.file.setHidden(!files && !news);
        if self.drops.replace(files) == files { return; }
        // SAFETY: konstanta sistem yang selalu ada sejak macOS 10.13.
        if files { self.view.registerForDraggedTypes(&NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }])); } else { self.view.unregisterDraggedTypes(); }
    }
}

thread_local! {
    /// Hanya pernah diakses dari thread utama.
    static OPEN: RefCell<HashMap<u64, Live>> = RefCell::default();
}

#[derive(Clone)]
pub struct Window { id: u64, video: Arc<Video> }

impl Window {
    /// Membuka jendela. Dipanggil dari thread selain thread utama.
    pub fn open(title: &str, size: (u32, u32), bar: Bar, video: VideoSize, send: impl Fn(Input) + Send + 'static, click: impl Fn(Click) + Send + Sync + 'static) -> Result<Self> {
        ensure!(MainThreadMarker::new().is_none(), "jendela sesi harus dibuka dari thread lain");
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Relaxed);
        let mut made = None;
        DispatchQueue::main().exec_sync(|| {
            let mtm = MainThreadMarker::new().expect("antrean utama berjalan di thread utama");
            made = Some(build(mtm, id, title, size, bar, video, Box::new(send), Arc::new(click)));
        });
        Ok(Self { id, video: Arc::new(made.context("thread utama tidak menjawab")?) })
    }

    pub fn refresh(&self) {
        let id = self.id;
        DispatchQueue::main().exec_async(move || OPEN.with_borrow(|o| if let Some(l) = o.get(&id) { l.refresh(); }));
    }

    pub fn close(&self) {
        let id = self.id;
        // Diambil dulu, karena `close` memanggil delegate yang mengubah daftar.
        DispatchQueue::main().exec_async(move || if let Some(w) = OPEN.with_borrow(|o| o.get(&id).map(|l| l.window.clone())) { w.close(); });
    }

    /// Menampilkan satu frame. Galat berarti decoder butuh keyframe baru.
    pub fn show(&self, annexb: &[u8], ts_us: u64) -> Result<()> { self.video.show(annexb, ts_us) }
}

fn subtitle(bar: &Bar) -> Retained<NSString> {
    let i = bar.0.lock().unwrap();
    let mut t = i.status.clone();
    if i.view_only { t += "   Hanya melihat"; }
    if i.dark == Some(true) { t += "   Layar di sana hitam"; }
    if i.moving.iter().any(|m| m.is_some()) { t += "   "; t += &summary(&i.moving); }
    if offers(&i.moving, Act::Accept) { t += ". Jawab lewat tombol File"; }
    NSString::from_str(&t)
}

#[allow(clippy::too_many_arguments)]
fn build(mtm: MainThreadMarker, id: u64, title: &str, (w, h): (u32, u32), bar: Bar, size: VideoSize, send: Box<dyn Fn(Input)>, click: OnClick) -> Video {
    // Seukuran video dalam piksel asli bila muat, paling besar 88% layar.
    let screen = NSScreen::mainScreen(mtm);
    let (area, dots) = screen.map_or((NSSize::new(1280.0, 800.0), 2.0), |s| (s.visibleFrame().size, s.backingScaleFactor()));
    let (vw, vh) = (w as f64 / dots, h as f64 / dots);
    let k = 1f64.min(area.width * 0.88 / vw).min(area.height * 0.88 / vh);
    let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new((vw * k).max(480.0), (vh * k).max(300.0)));

    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
    // SAFETY: jendela tidak dilepas AppKit saat ditutup; `OPEN` yang memilikinya.
    let window = unsafe {
        let win = NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), rect, style, NSBackingStoreType::Buffered, false);
        win.setReleasedWhenClosed(false);
        win
    };
    window.setTitle(&NSString::from_str(title));
    window.setSubtitle(&subtitle(&bar));
    window.setBackgroundColor(Some(&NSColor::blackColor()));
    window.setContentMinSize(NSSize::new(480.0, 300.0));
    window.setTabbingMode(NSWindowTabbingMode::Disallowed);
    window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenPrimary);
    window.setAcceptsMouseMovedEvents(true);

    // SAFETY: konstanta sistem yang selalu ada sejak macOS 10.8.
    let layer = unsafe {
        let l = AVSampleBufferDisplayLayer::new();
        if let Some(g) = AVLayerVideoGravityResizeAspect { l.setVideoGravity(g); }
        l
    };
    let view = View::new(mtm, rect, size, send, click);
    // Lapisan dipasang sebelum `wantsLayer`, supaya view memakainya apa adanya.
    view.setLayer(Some(&layer));
    view.setWantsLayer(true);
    window.setContentView(Some(&view));

    let delegate = Delegate::new(mtm, id, view.clone(), bar.clone());
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let file = NSTitlebarAccessoryViewController::new(mtm);
    // SAFETY: `showFiles:` ada di `Delegate`, yang hidup selama jendelanya.
    let button = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("File"), Some(&delegate), Some(sel!(showFiles:)), mtm) };
    button.sizeToFit();
    file.setView(&button);
    file.setLayoutAttribute(NSLayoutAttribute::Right);
    file.setHidden(true);
    window.addTitlebarAccessoryViewController(&file);
    window.center();
    window.makeKeyAndOrderFront(None);
    window.makeFirstResponder(Some(&view));
    OPEN.with_borrow_mut(|o| o.insert(id, Live { window, bar, view, file, drops: Cell::new(false), _delegate: delegate }));
    Video { layer: Layer(layer), format: Mutex::default() }
}

// ---------------------------------------------------------------- video

struct Layer(Retained<AVSampleBufferDisplayLayer>);
// SAFETY: hanya metode antrean sampel (`enqueue`, `flush`, `status`) yang dipakai
// di luar thread utama, dan Apple mengizinkannya dari antrean mana pun.
unsafe impl Send for Layer {}
unsafe impl Sync for Layer {}

#[derive(Default)]
struct Format { now: h264::Parameters, made: Option<CFRetained<CMFormatDescription>> }
// SAFETY: CMFormatDescription tidak bisa diubah setelah dibuat.
unsafe impl Send for Format {}

struct Video { layer: Layer, format: Mutex<Format> }

fn ok(status: i32, what: &str) -> Result<()> { ensure!(status == 0, "{what}: {status}"); Ok(()) }

// Penggantinya, `sampleBufferRenderer`, baru ada di macOS 14.
#[allow(deprecated)]
impl Video {
    fn show(&self, annexb: &[u8], ts_us: u64) -> Result<()> {
        let f = h264::split(annexb);
        let mut format = self.format.lock().unwrap();
        if format.now.update(&f) && format.now.complete() { format.made = Some(describe(&format.now)?); }
        let made = format.made.as_ref().context("menunggu keyframe")?;
        if f.body.is_empty() { return Ok(()); }
        let sample = sample(&f.body, made, ts_us)?;
        let l = &self.layer.0;
        // SAFETY: lihat `Layer`.
        unsafe {
            if l.status() == AVQueuedSampleBufferRenderingStatus::Failed || l.requiresFlushToResumeDecoding() {
                l.flush();
                anyhow::bail!("decoder perlu dimulai ulang");
            }
            l.enqueueSampleBuffer(&sample);
        }
        Ok(())
    }
}

pub(crate) fn describe(p: &h264::Parameters) -> Result<CFRetained<CMFormatDescription>> {
    let mut sets = [NonNull::from(&p.sps[..]).cast::<u8>(), NonNull::from(&p.pps[..]).cast::<u8>()];
    let mut sizes = [p.sps.len(), p.pps.len()];
    let mut out: *const CMFormatDescription = ptr::null();
    // SAFETY: kedua larik berisi dua unsur dan hidup selama pemanggilan. Hasilnya
    // sudah dimiliki pemanggil (aturan Create).
    unsafe {
        ok(CMVideoFormatDescriptionCreateFromH264ParameterSets(None, 2, NonNull::from(&mut sets).cast(), NonNull::from(&mut sizes).cast(), 4, NonNull::from(&mut out)), "format video")?;
        Ok(CFRetained::from_raw(NonNull::new(out.cast_mut()).context("format video kosong")?))
    }
}

pub(crate) fn sample(body: &[u8], format: &CMFormatDescription, ts_us: u64) -> Result<CFRetained<CMSampleBuffer>> {
    let (mut block, mut out): (*mut CMBlockBuffer, *mut CMSampleBuffer) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: CoreMedia mengalokasikan `body.len()` byte (AssureMemoryNow), lalu
    // isinya disalin; `body` tidak dipakai lagi setelah fungsi ini.
    unsafe {
        ok(CMBlockBuffer::create_with_memory_block(None, ptr::null_mut(), body.len(), None, ptr::null(), 0, body.len(), kCMBlockBufferAssureMemoryNowFlag, NonNull::from(&mut block)), "buffer video")?;
        let block = CFRetained::from_raw(NonNull::new(block).context("buffer video kosong")?);
        ok(CMBlockBuffer::replace_data_bytes(NonNull::from(body).cast(), &block, 0, body.len()), "menyalin video")?;
        let time = CMSampleTimingInfo { duration: kCMTimeInvalid, presentationTimeStamp: CMTime::new(ts_us as i64, 1_000_000), decodeTimeStamp: kCMTimeInvalid };
        let size = body.len();
        ok(CMSampleBuffer::create_ready(None, Some(&block), Some(format), 1, 1, &time, 1, &size, NonNull::from(&mut out)), "sampel video")?;
        let s = CFRetained::from_raw(NonNull::new(out).context("sampel video kosong")?);
        // Tampilkan segera, tanpa menunggu waktunya: ini layar langsung, bukan film.
        if let Some(list) = s.sample_attachments_array(true) {
            let dict = list.value_at_index(0).cast::<CFMutableDictionary>();
            CFMutableDictionary::set_value(dict.as_ref(), ptr::from_ref(kCMSampleAttachmentKey_DisplayImmediately).cast(), kCFBooleanTrue.map_or(ptr::null(), |t| ptr::from_ref(t).cast()));
        }
        Ok(s)
    }
}

// ---------------------------------------------------------------- input

struct ViewState { send: RefCell<Option<Box<dyn Fn(Input)>>>, size: VideoSize, keys: RefCell<Keyboard>, wheel: RefCell<Wheel>, click: OnClick }

define_class!(
    // SAFETY: NSView boleh diturunkan, dan kelas ini tidak punya `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "FalDeskVideoView"]
    #[ivars = ViewState]
    struct View;

    impl View {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool { true }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool { true }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, e: &NSEvent) { self.point(e); }
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, e: &NSEvent) { self.point(e); }
        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, e: &NSEvent) { self.point(e); }
        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, e: &NSEvent) { self.point(e); }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) { self.click(e, true); }
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, e: &NSEvent) { self.click(e, false); }
        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, e: &NSEvent) { self.click(e, true); }
        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, e: &NSEvent) { self.click(e, false); }
        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, e: &NSEvent) { self.click(e, true); }
        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, e: &NSEvent) { self.click(e, false); }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, e: &NSEvent) {
            self.point(e);
            let turned = self.ivars().wheel.borrow_mut().turn(e.scrollingDeltaX(), e.scrollingDeltaY(), e.hasPreciseScrollingDeltas());
            if let Some(i) = turned { self.send(i); }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, e: &NSEvent) { self.key(e, true); }
        #[unsafe(method(keyUp:))]
        fn key_up(&self, e: &NSEvent) { self.key(e, false); }

        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, e: &NSEvent) {
            let all = self.ivars().keys.borrow_mut().modifiers(e.keyCode(), e.modifierFlags().0 as usize);
            for i in all { self.send(i); }
        }

        /// Kombinasi Command datang lewat sini sebelum menu aplikasi, jadi Cmd+C
        /// sampai ke Windows. Ctrl+Cmd dibiarkan, misalnya untuk layar penuh.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, e: &NSEvent) -> bool {
            let flags = e.modifierFlags().0 as usize;
            let ours = flags & COMMAND != 0 && flags & CONTROL == 0;
            if ours { self.key(e, true); }
            ours
        }
    }

    unsafe impl NSObjectProtocol for View {}

    /// Didaftarkan hanya selama PC tujuan menerima file; lihat `Live::refresh`.
    unsafe impl NSDraggingDestination for View {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, _: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation { NSDragOperation::Copy }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            // SAFETY: konstanta sistem yang selalu ada sejak macOS 10.13.
            let kind = unsafe { NSPasteboardTypeFileURL };
            let path = |i: Retained<NSPasteboardItem>| NSURL::URLWithString(&*i.stringForType(kind)?)?.path().map(|p| PathBuf::from(p.to_string()));
            let all: Vec<PathBuf> = info.draggingPasteboard().pasteboardItems().map(|l| l.iter().filter_map(path).collect()).unwrap_or_default();
            let any = !all.is_empty();
            if any { (self.ivars().click)(Click::Wish(Wish::Send(all))); }
            any
        }
    }
);

impl View {
    fn new(mtm: MainThreadMarker, frame: NSRect, size: VideoSize, send: Box<dyn Fn(Input)>, click: OnClick) -> Retained<Self> {
        let state = ViewState { send: RefCell::new(Some(send)), size, keys: RefCell::default(), wheel: RefCell::default(), click };
        let this = Self::alloc(mtm).set_ivars(state);
        // SAFETY: tanda tangan `initWithFrame:` milik NSView.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn send(&self, i: Input) { if let Some(f) = &*self.ivars().send.borrow() { f(i); } }

    fn key(&self, e: &NSEvent, down: bool) {
        let i = self.ivars().keys.borrow_mut().press(e.keyCode(), down, e.modifierFlags().0 as usize);
        if let Some(i) = i { self.send(i); }
    }

    fn point(&self, e: &NSEvent) {
        let (p, b) = (self.convertPoint_fromView(e.locationInWindow(), None), self.bounds().size);
        // Titik nol AppKit di kiri bawah.
        if let Some((x, y)) = to_host(self.ivars().size.get(), (b.width as u32, b.height as u32), p.x as i32, (b.height - p.y) as i32) { self.send(Input::MouseMove { x, y }); }
    }

    fn click(&self, e: &NSEvent, down: bool) {
        self.point(e);
        let n = e.buttonNumber();
        let button = match n { 0 => Button::Left, 1 => Button::Right, 2 => Button::Middle, 3 => Button::X1, 4 => Button::X2, _ => return };
        self.send(Input::MouseButton { button, down });
    }

    fn release_all(&self) {
        self.ivars().keys.borrow_mut().clear();
        self.send(Input::ReleaseAll);
    }
}

struct DelegateState { id: u64, view: Retained<View>, bar: Bar }

/// Isi menu tombol File; nomornya menjadi `tag`.
const MENU: [&str; 4] = ["Kirim file...", "Kirim folder...", "Ambil file dari komputer itu...", "Ambil folder dari komputer itu..."];
/// Tombol kedua jalur transfer di menu yang sama: nomor ini, ditambah letaknya di sini.
const ACT: isize = 10;
/// Menghitamkan monitor di sana, atau menampilkannya lagi.
const DARK: isize = 8;
const LIGHT: isize = 9;
/// Mendahulukan transfer file, atau tidak lagi.
const FAST: isize = 6;
const CALM: isize = 7;
const ACTS: [(Lane, Act, &str); 6] = [
    (Lane::Get, Act::Accept, "Terima file itu"), (Lane::Get, Act::Refuse, "Tolak"), (Lane::Send, Act::Stop, "Batalkan pengiriman"),
    (Lane::Get, Act::Stop, "Batalkan pengambilan"), (Lane::Send, Act::Show, "Tunjukkan di komputer itu"), (Lane::Get, Act::Show, "Tunjukkan file"),
];

define_class!(
    // SAFETY: NSObject tidak punya syarat penurunan, dan kelas ini tidak punya `Drop`.
    #[unsafe(super(objc2::runtime::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FalDeskSessionDelegate"]
    #[ivars = DelegateState]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    impl Delegate {
        #[unsafe(method(showFiles:))]
        fn show_files(&self, button: &NSButton) {
            let mtm = self.mtm();
            let menu = NSMenu::new(mtm);
            let add = |title: &str, tag: isize| {
                // SAFETY: `pickFiles:` ada di kelas ini.
                let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(sel!(pickFiles:)), &NSString::new()) };
                // SAFETY: menunya selesai sebelum delegate ini dilepas.
                unsafe { item.setTarget(Some(self)) };
                item.setTag(tag);
                menu.addItem(&item);
            };
            let (files, dark, rush, now) = { let i = self.ivars().bar.0.lock().unwrap(); (i.files, i.dark, i.rush, ACTS.map(|(l, a, _)| i.moving[l as usize].as_ref().is_some_and(|m| m.acts.contains(&a)))) };
            for (n, on) in now.into_iter().enumerate() { if on { add(ACTS[n].2, ACT + n as isize); } }
            if files { for (n, t) in MENU.iter().enumerate() { add(t, n as isize); } }
            if let Some(on) = rush.filter(|_| files) { if on { add(&format!("\u{2713} {RUSH}"), CALM) } else { add(RUSH, FAST) } }
            if let Some(on) = dark { if on { add("Tampilkan lagi layar di sana", LIGHT) } else { add("Hitamkan layar di sana", DARK) } }
            let below = if button.isFlipped() { button.bounds().size.height + 4.0 } else { -4.0 };
            menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0.0, below), Some(button));
        }

        #[unsafe(method(pickFiles:))]
        fn pick_files(&self, item: &NSMenuItem) {
            let click = self.ivars().view.ivars().click.clone();
            match item.tag() {
                n if n >= ACT => { let (l, a, _) = ACTS[(n - ACT) as usize]; click(Click::Act(l, a)); }
                n @ (FAST | CALM) => click(Click::Rush(n == FAST)),
                n @ (DARK | LIGHT) => click(Click::Dark(n == DARK)),
                n @ (0 | 1) => crate::pick::choose_then(n == 1, "Kirim ke komputer tujuan", move |p| click(Click::Wish(Wish::Send(p)))),
                n => click(Click::Wish(Wish::Fetch { folder: n == 3 })),
            }
        }
    }

    unsafe impl NSWindowDelegate for Delegate {
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _: &NSNotification) { self.ivars().view.release_all(); self.front(false); }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _: &NSNotification) { self.front(true); }

        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _: &NSWindow) -> bool {
            !offers(&self.ivars().bar.0.lock().unwrap().moving, Act::Stop) || confirm(self.mtm(), "Putuskan sesi?", "Transfer file belum selesai dan akan dibatalkan.", "Putuskan")
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _: &NSNotification) {
            // Melepas pengirim input mengakhiri sesi.
            self.ivars().view.ivars().send.take();
            let id = self.ivars().id;
            // Ditunda: delegate ini sendiri ikut dilepas bersama jendelanya.
            DispatchQueue::main().exec_async(move || { let gone = OPEN.with_borrow_mut(|o| o.remove(&id)); drop(gone); });
        }
    }
);

impl Delegate {
    fn front(&self, on: bool) { (self.ivars().view.ivars().click)(Click::Front(on)); }

    fn new(mtm: MainThreadMarker, id: u64, view: Retained<View>, bar: Bar) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateState { id, view, bar });
        // SAFETY: `init` milik NSObject.
        unsafe { msg_send![super(this), init] }
    }
}
