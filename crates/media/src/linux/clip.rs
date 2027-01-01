//! Kabar tentang clipboard X11. Isinya sendiri dibaca `arboard`.
use crate::x11::{connect, wait};
use anyhow::{Context, Result};
use arboard::Clipboard;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::*;

static COUNT: AtomicU64 = AtomicU64::new(1);
/// Isi yang terakhir dilihat `private`, supaya tidak ditanyakan dua kali.
static KINDS: Mutex<Vec<String>> = Mutex::new(vec![]);

/// Di X11 isi clipboard dilayani pemiliknya, dan hilang bila pemiliknya dilepas. Jadi yang ini tidak pernah dilepas.
pub fn open() -> Result<MutexGuard<'static, Clipboard>> {
    static KEPT: OnceLock<Mutex<Clipboard>> = OnceLock::new();
    if KEPT.get().is_none() { let _ = KEPT.set(Mutex::new(Clipboard::new()?)); }
    KEPT.get().context("clipboard").map(|k| k.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Berubah setiap kali ada yang menyalin. Server X yang mengabarkannya.
pub fn count() -> u64 {
    static WATCH: Once = Once::new();
    WATCH.call_once(|| { std::thread::spawn(|| if let Err(e) = watch() { tracing::warn!("kabar clipboard: {e:#}"); }); });
    COUNT.load(Relaxed)
}

fn watch() -> Result<()> {
    let (c, s) = connect()?;
    c.xfixes_query_version(5, 0)?.reply()?;
    let board = c.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
    c.xfixes_select_selection_input(s.root, board, SelectionEventMask::SET_SELECTION_OWNER)?;
    c.flush()?;
    loop { if let Event::XfixesSelectionNotify(_) = c.wait_for_event()? { COUNT.fetch_add(1, Relaxed); } }
}

/// Jenis isi yang ditawarkan pemilik clipboard. Kosong bila tidak ada yang menyalin.
fn kinds() -> Result<Vec<String>> {
    let (c, s) = connect()?;
    let id = c.generate_id()?;
    c.create_window(0, id, s.root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())?;
    let atom = |n: &[u8]| -> Result<Atom> { Ok(c.intern_atom(false, n)?.reply()?.atom) };
    let (board, targets, to) = (atom(b"CLIPBOARD")?, atom(b"TARGETS")?, atom(b"FALDESK")?);
    c.convert_selection(id, board, targets, to, x11rb::CURRENT_TIME)?;
    let end = Instant::now() + Duration::from_millis(500);
    loop {
        match c.poll_for_event()? {
            Some(Event::SelectionNotify(n)) if n.property == x11rb::NONE => return Ok(vec![]),
            Some(Event::SelectionNotify(_)) => break,
            Some(_) => {}
            None => wait(&c, end.checked_duration_since(Instant::now()).context("pemilik clipboard tidak menjawab")?),
        }
    }
    let list = c.get_property(true, id, to, AtomEnum::ANY, 0, 1024)?.reply()?;
    let names: Vec<_> = list.value32().into_iter().flatten().filter_map(|a| c.get_atom_name(a).ok()).collect();
    Ok(names.into_iter().filter_map(|n| Some(String::from_utf8_lossy(&n.reply().ok()?.name).into_owned())).collect())
}

pub fn files() -> bool { KINDS.lock().unwrap().iter().any(|k| k == "text/uri-list" || k == "x-special/gnome-copied-files") }

/// Pengelola password menandai salinannya.
pub fn private() -> Result<bool> {
    let now = kinds()?;
    let hidden = now.iter().any(|k| k == "x-kde-passwordManagerHint");
    *KINDS.lock().unwrap() = now;
    Ok(hidden)
}
