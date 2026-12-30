//! Pemilih file bawaan macOS. Panelnya hidup di thread utama, seperti jendela lain.
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSModalResponse, NSModalResponseOK, NSOpenPanel};
use objc2_foundation::NSString;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

thread_local! {
    /// Hanya pernah diakses dari thread utama.
    static OPEN: RefCell<HashMap<u64, Retained<NSOpenPanel>>> = RefCell::default();
}

#[derive(Default)]
struct State { done: Option<Vec<PathBuf>>, waker: Option<Waker> }

/// Hasil pilihan; kosong bila ditutup. Melepasnya menutup panelnya.
pub struct Choice { id: u64, state: Arc<Mutex<State>> }

impl Future for Choice {
    type Output = Vec<PathBuf>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context) -> Poll<Self::Output> {
        let mut s = self.state.lock().unwrap();
        s.waker = Some(cx.waker().clone());
        s.done.take().map_or(Poll::Pending, Poll::Ready)
    }
}

impl Drop for Choice {
    fn drop(&mut self) {
        let id = self.id;
        // SAFETY: `cancel` tidak memakai pengirimnya.
        // Dikeluarkan dulu, karena `cancel` memanggil penutupnya yang juga mengubah daftar.
        DispatchQueue::main().exec_async(move || { let p = OPEN.with_borrow_mut(|o| o.remove(&id)); if let Some(p) = p { unsafe { p.cancel(None) }; } });
    }
}

pub fn choose(folder: bool, title: &str) -> Choice {
    let state = Arc::new(Mutex::new(State::default()));
    let s = state.clone();
    let id = show(folder, title, move |p| {
        let mut s = s.lock().unwrap();
        s.done = Some(p);
        if let Some(w) = s.waker.take() { w.wake(); }
    });
    Choice { id, state }
}

/// Seperti [`choose`], untuk pemanggil yang tidak bisa menunggu.
pub fn choose_then(folder: bool, title: &str, then: impl FnOnce(Vec<PathBuf>) + Send + 'static) { show(folder, title, |p| if !p.is_empty() { then(p) }); }

fn show(folder: bool, title: &str, then: impl FnOnce(Vec<PathBuf>) + Send + 'static) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let (id, title) = (NEXT.fetch_add(1, Relaxed), title.to_string());
    DispatchQueue::main().exec_async(move || {
        let mtm = MainThreadMarker::new().expect("antrean utama berjalan di thread utama");
        let p = NSOpenPanel::openPanel(mtm);
        p.setCanChooseFiles(!folder);
        p.setCanChooseDirectories(folder);
        p.setAllowsMultipleSelection(true);
        p.setMessage(Some(&NSString::from_str(&title)));
        p.setPrompt(Some(&NSString::from_str("Kirim")));
        let (panel, then) = (p.clone(), Cell::new(Some(then)));
        let done = RcBlock::new(move |r: NSModalResponse| {
            OPEN.with_borrow_mut(|o| o.remove(&id));
            let all = if r == NSModalResponseOK { panel.URLs().iter().filter_map(|u| u.path()).map(|p| PathBuf::from(p.to_string())).collect() } else { vec![] };
            if let Some(f) = then.take() { f(all); }
        });
        OPEN.with_borrow_mut(|o| o.insert(id, p.clone()));
        // FalDesk di Mac yang dikendalikan biasanya tidak sedang di depan.
        #[allow(deprecated)] // Penggantinya baru ada di macOS 14.
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        p.beginWithCompletionHandler(&done);
    });
    id
}
