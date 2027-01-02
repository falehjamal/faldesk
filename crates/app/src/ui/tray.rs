//! Menghubungkan inti dengan yang tampil di luar jendela utama: ikon baki, kartu
//! izin, dan tombol di tepi layar. Hanya di Windows; di Mac semuanya di jendela utama.
use super::{Visitor, wants};
use crate::control::Answer;
use crate::core::Core;
use anyhow::Result;
use eframe::egui;
use rf_media::desk::{Ask, Click, Desk, Guest, Scene};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

/// Yang diminta dari luar jendela, dan dikerjakan di `App::logic`.
#[derive(Default)]
pub struct Wish { pub show: AtomicBool, pub quit: AtomicBool, pub leave: AtomicBool }

pub fn start(title: &str, core: &Arc<Core>, ctx: &egui::Context, wish: &Arc<Wish>) -> Result<Desk> {
    let (c, ctx, wish) = (core.clone(), ctx.clone(), wish.clone());
    let on = move |click| match click {
        Click::Open => { wish.show.store(true, Relaxed); ctx.request_repaint(); }
        Click::Quit => { wish.quit.store(true, Relaxed); ctx.request_repaint(); }
        Click::Leave => { wish.leave.store(true, Relaxed); ctx.request_repaint(); }
        Click::Accepting(on) => c.set_accepting(on),
        Click::Kick(no) => c.kick(no),
        Click::Answer { no, yes, always } => c.answer(no, match (yes, always) { (false, _) => Answer::No, (true, false) => Answer::Once, (true, true) => Answer::Always }),
    };
    let c = core.clone();
    let desk = Desk::start(title, move || scene(&c), on)?;
    core.can_show_requests();
    Ok(desk)
}

fn scene(core: &Core) -> Scene {
    let (guests, input) = (Visitor::all(core), core.input_allowed());
    let tip = match (&guests[..], core.accepting()) {
        ([g], _) => format!("FalDesk: {} sedang tersambung", g.name),
        ([_, _, ..], _) => format!("FalDesk: {} orang sedang tersambung", guests.len()),
        ([], true) => "FalDesk: siap menerima koneksi".into(),
        ([], false) => "FalDesk: tidak menerima koneksi".into(),
    };
    let ask = core.request().map(|r| {
        Ask { no: r.no, what: wants(&r, input), name: r.name, left: r.until.saturating_duration_since(Instant::now()) }
    });
    let guests = guests.into_iter().map(|g| Guest { no: g.no, detail: g.detail(), note: if let Some(m) = g.moves.iter().find(|m| m.part.is_some()).or(g.moves.first()) { m.brief() } else if g.saved { "Bisa masuk lagi tanpa PIN.".into() } else { String::new() }, name: g.name }).collect();
    Scene { tip, accepting: core.accepting(), ask, guests }
}
