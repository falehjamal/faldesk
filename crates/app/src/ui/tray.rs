//! Menghubungkan inti dengan yang tampil di luar jendela utama: ikon baki, kartu
//! izin, dan tombol di tepi layar. Baru ada di Windows.
use super::Visitor;
use crate::control::Answer;
use crate::core::Core;
use anyhow::Result;
use eframe::egui;
use rf_media::desk::{Ask, Click, Desk, Guest, Scene};
use rf_net::Route;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

/// Yang diminta dari luar jendela, dan dikerjakan di `App::logic`.
#[derive(Default)]
pub struct Wish { pub show: AtomicBool, pub quit: AtomicBool }

pub fn start(title: &str, core: &Arc<Core>, ctx: &egui::Context, wish: &Arc<Wish>) -> Result<Desk> {
    let (c, ctx, wish) = (core.clone(), ctx.clone(), wish.clone());
    let on = move |click| match click {
        Click::Open => { wish.show.store(true, Relaxed); ctx.request_repaint(); }
        Click::Quit => { wish.quit.store(true, Relaxed); ctx.request_repaint(); }
        Click::Accepting(on) => c.set_accepting(on),
        Click::Kick => c.kick(),
        Click::Answer { no, yes, always } => c.answer(no, match (yes, always) { (false, _) => Answer::No, (true, false) => Answer::Once, (true, true) => Answer::Always }),
    };
    let c = core.clone();
    let desk = Desk::start(title, move || scene(&c), on)?;
    core.can_show_requests();
    Ok(desk)
}

fn scene(core: &Core) -> Scene {
    let (guest, input) = (Visitor::of(core), core.input_allowed());
    let tip = match (&guest, core.accepting()) {
        (Some(g), _) => format!("FalDesk: {} sedang tersambung", g.name),
        (None, true) => "FalDesk: siap menerima koneksi".into(),
        (None, false) => "FalDesk: tidak menerima koneksi".into(),
    };
    let ask = core.request().map(|r| {
        let what = if input { "Ingin mengendalikan PC ini" } else { "Ingin melihat layar PC ini" };
        let from = match r.route { Some(Route::Lan) => ", dari jaringan yang sama", Some(_) => ", lewat internet", None => "" };
        Ask { no: r.no, name: r.name, what: format!("{what}{from}. Izinkan hanya bila Anda mengenalnya."), left: r.until.saturating_duration_since(Instant::now()) }
    });
    let guest = guest.map(|g| Guest { since: g.at, detail: g.detail(), note: if !g.files.is_empty() { g.files.clone() } else if g.saved { "Bisa masuk lagi tanpa PIN.".into() } else { String::new() }, name: g.name });
    Scene { tip, accepting: core.accepting(), ask, guest }
}
