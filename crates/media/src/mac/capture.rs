//! Menangkap layar dengan ScreenCaptureKit. macOS mengecilkan layar Retina dan
//! mengubah warnanya di GPU, dan hanya mengirim gambar saat isinya berubah.
use crate::bar::picture;
use crate::gpu::{Gpu, RECT, Texture};
use crate::permit;
use anyhow::{Context, Result, anyhow, bail, ensure};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{CFDictionary, CFString};
use objc2_core_graphics::{CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGMainDisplayID, kCGColorSpaceSRGB};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange};
use objc2_foundation::{NSActivityOptions, NSArray, NSError, NSNumber, NSObject, NSProcessInfo, NSString};
use objc2_screen_capture_kit::*;
use std::ptr;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grab {
    New,
    Same,
    /// Di macOS ukuran yang berubah membuka ulang tangkapannya dari awal, lewat galat.
    Resized,
}

/// Jeda pemeriksaan ukuran dan letak layar.
const LOOK: Duration = Duration::from_millis(500);
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Slot { new: Option<Texture>, dead: Option<String> }

#[derive(Default)]
struct Mailbox { slot: Mutex<Slot>, came: Condvar }

define_class!(
    // SAFETY: NSObject tidak punya syarat penurunan, dan kelas ini tidak punya `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "FalDeskScreenOutput"]
    #[ivars = Arc<Mailbox>]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn arrived(&self, _: &SCStream, sample: &CMSampleBuffer, _: SCStreamOutputType) {
            if !complete(sample) { return; }
            // SAFETY: gambarnya dipegang sendiri, dan tidak diubah lagi oleh macOS sampai dilepas.
            let Some(image) = (unsafe { sample.image_buffer() }) else { return };
            // Yang belum sempat diambil diganti yang terbaru.
            self.ivars().slot.lock().unwrap().new = Some(Texture(image));
            self.ivars().came.notify_all();
        }
    }

    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _: &SCStream, e: &NSError) {
            self.ivars().slot.lock().unwrap().dead = Some(e.localizedDescription().to_string());
            self.ivars().came.notify_all();
        }
    }
);

/// Bukan kabar "tidak ada yang berubah" atau layar yang sedang kosong.
fn complete(s: &CMSampleBuffer) -> bool {
    // SAFETY: lampirannya larik berisi kamus, dan nilai kunci ini selalu NSNumber.
    unsafe {
        let Some(list) = s.sample_attachments_array(false).filter(|l| l.count() > 0) else { return false };
        let dict = list.value_at_index(0).cast::<CFDictionary>();
        let status = dict.as_ref().map_or(ptr::null(), |d| d.value(ptr::from_ref(SCStreamFrameInfoStatus).cast())).cast::<NSNumber>();
        status.as_ref().is_some_and(|n| n.integerValue() == SCFrameStatus::Complete.0)
    }
}

/// Letak layar, dan ukurannya dalam piksel.
type Shape = (RECT, (u32, u32));

fn shape(display: CGDirectDisplayID) -> Shape {
    let b = CGDisplayBounds(display);
    let (left, top) = (b.origin.x as i32, b.origin.y as i32);
    let points = (b.size.width as i32, b.size.height as i32);
    let mode = CGDisplayCopyDisplayMode(display);
    let pixels = (CGDisplayMode::pixel_width(mode.as_deref()) as u32, CGDisplayMode::pixel_height(mode.as_deref()) as u32);
    (RECT { left, top, right: left + points.0, bottom: top + points.1 }, if pixels.0 == 0 { (points.0 as u32, points.1 as u32) } else { pixels })
}

pub struct Capture {
    stream: Retained<SCStream>,
    _output: Retained<Output>,
    _queue: DispatchRetained<DispatchQueue>,
    mail: Arc<Mailbox>,
    display: CGDirectDisplayID,
    shape: Shape,
    looked: Instant,
    last: Option<Texture>,
    size: (u32, u32),
    /// Selama hidup, layarnya tidak padam sendiri.
    awake: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

fn said(e: *mut NSError) -> Option<String> {
    // SAFETY: penunjuk dari macOS, sah selama pemanggilan ini.
    unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string())
}

/// Penutup yang meneruskan galatnya; `None` berarti berhasil.
fn report(to: Sender<Option<String>>) -> RcBlock<dyn Fn(*mut NSError)> { RcBlock::new(move |e| { let _ = to.send(said(e)); }) }

impl Capture {
    /// Membuka monitor ke-`index`; 0 selalu monitor utama.
    pub fn open(index: usize) -> Result<(Gpu, Self)> {
        ensure!(permit::screen(), "izin Perekaman Layar belum diberikan");
        wake_display();
        let display = find(index)?;
        // SAFETY: semua objeknya hidup sampai `Capture` dilepas, dan konstantanya
        // ada sejak macOS 12.3, versi terendah yang didukung.
        unsafe {
            let id = display.displayID();
            let shape = shape(id);
            let r = shape.0;
            let size = picture(((r.right - r.left) as u32, (r.bottom - r.top) as u32), shape.1);
            let filter = SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &NSArray::new());
            let c = SCStreamConfiguration::new();
            c.setWidth(size.0 as usize);
            c.setHeight(size.1 as usize);
            c.setMinimumFrameInterval(CMTime::new(1, 60));
            // Satu sedang ditangkap, satu di kotak surat, satu di encoder, satu cadangan.
            c.setQueueDepth(4);
            c.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            c.setColorMatrix(kCVImageBufferYCbCrMatrix_ITU_R_709_2);
            c.setColorSpaceName(kCGColorSpaceSRGB);
            // Kursornya digambar pengendali, jadi tidak menunggu jaringan.
            c.setShowsCursor(false);
            let mail = Arc::<Mailbox>::default();
            let output: Retained<Output> = msg_send![super(Output::alloc().set_ivars(mail.clone())), init];
            let queue = DispatchQueue::new("app.faldesk.layar", None);
            let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &c, Some(ProtocolObject::from_ref(&*output)));
            stream.addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*output), SCStreamOutputType::Screen, Some(&queue)).map_err(|e| anyhow!("tangkapan layar: {}", e.localizedDescription()))?;
            let (tx, rx) = channel();
            stream.startCaptureWithCompletionHandler(Some(&report(tx)));
            if let Some(e) = rx.recv_timeout(PATIENCE).context("macOS tidak memulai tangkapan layar")? { bail!("tangkapan layar: {e}"); }
            let awake = NSProcessInfo::processInfo().beginActivityWithOptions_reason(NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled, &NSString::from_str("Layar sedang dikendalikan"));
            Ok((Gpu, Self { stream, _output: output, _queue: queue, mail, display: id, shape, looked: Instant::now(), last: None, size, awake }))
        }
    }

    pub fn size(&self) -> (u32, u32) { self.size }

    /// Isi layar terakhir. Baru ada setelah `grab` pertama yang menjawab `New`.
    pub fn texture(&self) -> &Texture { self.last.as_ref().expect("belum ada gambar") }

    /// Letak monitor di antara semua monitor, untuk memetakan mouse.
    pub fn desktop_rect(&self) -> Result<RECT> { Ok(self.shape.0) }

    pub fn grab(&mut self, _: &Gpu, timeout: Duration) -> Result<Grab> {
        if self.looked.elapsed() > LOOK {
            self.looked = Instant::now();
            ensure!(shape(self.display) == self.shape, "ukuran atau letak layar berubah");
        }
        let empty = |s: &mut Slot| s.new.is_none() && s.dead.is_none();
        let mut s = self.mail.came.wait_timeout_while(self.mail.slot.lock().unwrap(), timeout, empty).unwrap().0;
        if let Some(e) = &s.dead { bail!("tangkapan layar berhenti: {e}"); }
        Ok(match s.new.take() { Some(t) => { self.last = Some(t); Grab::New } None => Grab::Same })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let (tx, rx) = channel();
        // SAFETY: menghentikan yang sudah berhenti hanya melaporkan galat.
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&report(tx))); }
        // Ditunggu, supaya tidak ada gambar yang datang setelah kotak suratnya dilepas.
        let _ = rx.recv_timeout(Duration::from_secs(2));
        // SAFETY: pasangan `beginActivityWithOptions_reason`.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.awake) };
    }
}

fn find(index: usize) -> Result<Retained<SCDisplay>> {
    /// Hanya berpindah thread sekali, lewat saluran.
    struct Moved(Retained<SCDisplay>);
    // SAFETY: SCDisplay hanya catatan nomor dan ukuran, tidak pernah berubah.
    unsafe impl Send for Moved {}
    let (tx, rx) = channel::<Result<Moved, String>>();
    let done = RcBlock::new(move |c: *mut SCShareableContent, e: *mut NSError| {
        // SAFETY: penunjuk dari macOS, sah selama pemanggilan ini.
        let found = unsafe { c.as_ref() }.ok_or_else(|| said(e).unwrap_or_else(|| "tidak ada jawaban".into())).and_then(|c| {
            let all = unsafe { c.displays() };
            let main = CGMainDisplayID();
            let d = if index == 0 { all.iter().find(|d| unsafe { d.displayID() } == main) } else { all.iter().filter(|d| unsafe { d.displayID() } != main).nth(index - 1) };
            d.map(Moved).ok_or_else(|| format!("monitor {index} tidak ditemukan"))
        });
        let _ = tx.send(found);
    });
    // SAFETY: penutupnya disalin macOS selama masih dibutuhkan.
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&done) };
    rx.recv_timeout(PATIENCE).context("macOS tidak menjawab daftar layar")?.map(|m| m.0).map_err(|e| anyhow!("daftar layar: {e}"))
}

/// Layar yang padam tidak bisa ditangkap, jadi dinyalakan seperti saat mouse digerakkan.
fn wake_display() {
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" { fn IOPMAssertionDeclareUserActivity(name: &CFString, kind: i32, id: *mut u32) -> i32; }
    let mut id = 0;
    // SAFETY: `id` ditulis selama pemanggilan; 0 berarti pengguna di komputer ini.
    let r = unsafe { IOPMAssertionDeclareUserActivity(&CFString::from_static_str("FalDesk"), 0, &mut id) };
    if r != 0 { tracing::debug!("menyalakan layar: {r}"); }
}
