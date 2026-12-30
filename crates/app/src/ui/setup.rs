//! Jendela kecil yang muncul saat exe dibuka sebelum dipasang.
use super::parts::{Kind, button, say};
use super::theme::{self, ink, regular, semi};
use super::{TAGLINE, logo, window_icon};
use crate::install;
use crate::store::Prefs;
use anyhow::{Result, anyhow};
use eframe::egui::{self, Align, CentralPanel, Frame, Layout, Margin, Ui, vec2};
use std::sync::mpsc;

/// Berbeda dari jendela utama, supaya tidak tertukar saat yang lama ditutup.
const TITLE: &str = "Memasang FalDesk";

#[derive(Clone)]
pub(super) enum Stage { Ask, Working, Failed(String) }

pub(super) struct Setup { pub old: Option<String>, pub stage: Stage, done: Option<mpsc::Receiver<Result<(), String>>>, logo: egui::TextureHandle, #[cfg(debug_assertions)] shots: Option<super::shots::Shots> }

/// `old`: versi yang sudah terpasang.
pub fn run(old: Option<String>) -> Result<()> {
    rf_media::init_process();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title(TITLE).with_inner_size([420.0, 440.0]).with_resizable(false).with_maximize_button(false).with_icon(window_icon()),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(TITLE, options, Box::new(|cc| {
        theme::install(&cc.egui_ctx);
        theme::set_look(&cc.egui_ctx, Prefs::load().look);
        Ok(Box::new(Setup { old, stage: Stage::Ask, done: None, logo: logo(&cc.egui_ctx), #[cfg(debug_assertions)] shots: super::shots::Shots::from_env() }))
    })).map_err(|e| anyhow!("{e}"))
}

/// Berjalan di thread sendiri, karena menunggu pengguna menjawab permintaan izin.
fn install() -> Result<(), String> {
    match install::elevate("--install") {
        Ok(true) => {}
        Ok(false) => return Err("Izin tidak diberikan, jadi FalDesk belum dipasang.".into()),
        Err(e) => return Err(format!("Pemasangan gagal: {e:#}.")),
    }
    let closed = rf_media::window::close_other("FalDesk");
    // Setelah yang lama ditutup, supaya tidak ditimpa olehnya.
    let mut p = Prefs::load();
    if std::mem::take(&mut p.portable) { let _ = p.save(); }
    if !closed { return Err("Sudah terpasang. Tutup FalDesk yang masih terbuka, lalu buka lagi dari menu Start.".into()); }
    install::open_installed().map_err(|e| format!("Sudah terpasang, tapi tidak bisa dibuka: {e:#}."))
}

impl Setup {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
        let i = ink(ui);
        CentralPanel::default().frame(Frame::new().fill(i.bg).inner_margin(Margin { left: 36, right: 36, top: 44, bottom: 28 })).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.image((self.logo.id(), vec2(88.0, 88.0)));
                ui.add_space(18.0);
                say(ui, "FalDesk", semi(26.0), i.text);
                ui.add_space(4.0);
                say(ui, TAGLINE, regular(14.0), i.dim);
                ui.add_space(22.0);
                let (text, color) = match (&self.stage, &self.old) {
                    (Stage::Failed(m), _) => (m.clone(), i.bad),
                    (Stage::Working, _) => ("Jawab Ya bila Windows meminta izin.".into(), i.dim),
                    (Stage::Ask, Some(v)) => (format!("Versi {v} sudah terpasang. Perbarui ke versi {}? FalDesk yang terbuka akan ditutup dulu.", install::VERSION), i.dim),
                    (Stage::Ask, None) => ("Dipasang untuk semua pengguna PC ini, dengan ikon di menu Start dan desktop.".into(), i.dim),
                };
                ui.add(egui::Label::new(egui::RichText::new(text).font(regular(13.5)).color(color)).wrap());
            });
            ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                let (size, busy) = (vec2(ui.available_width(), 44.0), matches!(self.stage, Stage::Working));
                let (yes, no) = if self.old.is_some() { ("Perbarui", "Nanti saja") } else { ("Pasang", "Pakai tanpa memasang") };
                if button(ui, no, None, Kind::Quiet, size, !busy).clicked() { self.skip(ui.ctx()); }
                ui.add_space(10.0);
                if button(ui, if busy { "Memasang..." } else { yes }, None, Kind::Solid, size, !busy).clicked() {
                    let (tx, rx) = mpsc::channel();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || { let _ = tx.send(install()); ctx.request_repaint(); });
                    (self.stage, self.done) = (Stage::Working, Some(rx));
                }
            });
        });
    }

    fn skip(&mut self, ctx: &egui::Context) {
        let r = if self.old.is_some() { install::open_installed() } else {
            let mut p = Prefs::load();
            p.portable = true;
            p.save().and_then(|_| install::again(None))
        };
        match r { Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close), Err(e) => self.stage = Stage::Failed(format!("{e:#}.")) }
    }
}

impl eframe::App for Setup {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        #[cfg(debug_assertions)]
        if let Some(mut s) = self.shots.take() { s.step_setup(self, ui); self.shots = Some(s); return; }
        match self.done.as_ref().and_then(|d| d.try_recv().ok()) {
            Some(Ok(())) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
            Some(Err(m)) => self.stage = Stage::Failed(m),
            None => {}
        }
        self.draw(ui);
    }
}
