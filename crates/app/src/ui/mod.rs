//! Jendela utama: kiri PC ini, kanan PC yang mau dikendalikan.
mod icons;
mod parts;
#[cfg(windows)]
pub mod setup;
#[cfg(debug_assertions)]
mod shots;
mod theme;

use crate::control::Source;
use crate::core::{CAN_HOST, Core, Join, Net, Step, To, View};
use crate::words::{pasted, to_share};
use crate::store::{self, Look, Prefs};
use anyhow::{Result, anyhow};
use eframe::egui::{self, Align, CentralPanel, Color32, Frame, Id, Key, Layout, Margin, Modal, Panel, ScrollArea, Ui, vec2};
use parts::{Kind, button, dim, dot, field, hairline, icon_button, pc_row, pin_field, say, segmented, toggle};
use icons::Icon;
use rf_proto::id;
use std::time::{Duration, Instant};
use theme::{ink, regular, semi};

pub const TAGLINE: &str = "Lightweight. Fast. Reliable.";
const ICON: &[u8] = include_bytes!("../../assets/icon-128.rgba");

/// Hanya satu yang boleh terbuka. Build pengembangan bisa berdampingan dengan
/// yang sedang dipakai lewat `RF_ALONE`.
pub fn instance() -> &'static str { if cfg!(debug_assertions) && std::env::var_os("RF_ALONE").is_some() { "FalDesk uji" } else { "FalDesk" } }

pub fn run() -> Result<()> {
    rf_media::init_process();
    // Memotret contoh boleh berdampingan dengan aplikasi yang sedang dipakai.
    let demo = cfg!(debug_assertions) && std::env::var_os("RF_SHOTS").is_some();
    if !demo && !rf_media::window::first_instance(instance()) { return Ok(()); }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title(instance()).with_inner_size([880.0, 580.0]).with_min_inner_size([760.0, 540.0]).with_icon(window_icon()),
        centered: true,
        ..Default::default()
    };
    eframe::run_native("FalDesk", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx))))).map_err(|e| anyhow!("{e}"))
}

/// Ikon kosong berarti memakai ikon dari paket .app, yang bentuknya khas Mac.
fn window_icon() -> egui::IconData {
    if cfg!(target_os = "macos") { egui::IconData::default() } else { egui::IconData { rgba: ICON.to_vec(), width: 128, height: 128 } }
}

/// Mipmap, karena logonya digambar jauh lebih kecil dari gambarnya.
fn logo(ctx: &egui::Context) -> egui::TextureHandle {
    let smooth = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
    ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied([128, 128], ICON), smooth)
}

const HERE: &str = if cfg!(target_os = "macos") { "Mac ini" } else { "PC ini" };

/// Semua yang perlu digambar, dikumpulkan sekali per frame.
#[derive(Clone)]
struct Face { can_host: bool, view: View, pin: String, open: bool, input: bool, guest: Option<Visitor> }

#[derive(Clone)]
struct Visitor { name: String, since: Duration, link: String }

impl Face {
    fn of(core: &Core) -> Self {
        let guest = core.guest().map(|g| Visitor {
            since: g.since.elapsed(),
            link: g.path().map_or_else(|| "...".into(), |p| format!("{}, {} ms", p.route, p.rtt.as_millis().max(1))),
            name: g.name,
        });
        Self { can_host: CAN_HOST, view: core.view(), pin: core.pin(), open: core.accepting(), input: core.input_allowed(), guest }
    }

    /// Saat pengendali gagal dimulai: hanya pesan kesalahannya.
    fn broken(e: &str) -> Self {
        let view = View { prefs: Prefs::load(), server: None, id: None, net: Net::LanOnly, lan: vec![], join: Join::Idle, note: None, broken: Some(e.into()), sessions: 0, update: None };
        Self { can_host: CAN_HOST, view, pin: "------".into(), open: false, input: false, guest: None }
    }
}

/// `send`: PIN sudah lengkap sejak awal, jadi langsung disambungkan.
struct Ask { to: To, pin: String, send: bool, sent: bool, wrong: Option<String>, focus: bool }
struct Edit { name: String, code: String, error: Option<String> }

struct App {
    core: Result<Core, String>,
    typed: String,
    ask: Option<Ask>,
    edit: Option<Edit>,
    copied: Option<Instant>,
    logo: egui::TextureHandle,
    /// Dialog "masih ada sesi" saat jendela mau ditutup.
    leaving: bool,
    #[cfg(debug_assertions)]
    shots: Option<shots::Shots>,
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        theme::install(ctx);
        #[cfg(debug_assertions)]
        let shots = shots::Shots::from_env();
        #[cfg(debug_assertions)]
        let skip = shots.is_some();
        #[cfg(not(debug_assertions))]
        let skip = false;
        let c = ctx.clone();
        let core = if skip { Err("contoh".into()) } else { Core::start(Source::Screen(0), move || c.request_repaint()).map_err(|e| format!("{e:#}")) };
        if let Ok(core) = &core { theme::set_look(ctx, core.view().prefs.look); }
        Self { core, typed: String::new(), ask: None, edit: None, copied: None, logo: logo(ctx), leaving: false, #[cfg(debug_assertions)] shots }
    }

    fn tell(&self, f: impl FnOnce(&Core)) { if let Ok(c) = &self.core { f(c); } }

    fn ask(&mut self, to: To, pin: Option<String>) { self.ask = Some(Ask { to, send: pin.is_some(), focus: pin.is_none(), pin: pin.unwrap_or_default(), sent: false, wrong: None }); }

    // ------------------------------------------------------------ PC ini

    fn mine(&mut self, ui: &mut Ui, f: &Face) {
        let i = ink(ui);
        ui.horizontal(|ui| {
            ui.set_height(38.0);
            ui.image((self.logo.id(), vec2(36.0, 36.0)));
            ui.vertical(|ui| {
                say(ui, "FalDesk", semi(17.0), i.text);
                say(ui, TAGLINE, regular(11.5), i.dim);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| if icon_button(ui, Icon::Gear, "Pengaturan").clicked() {
                self.edit = Some(Edit { name: f.view.prefs.name.clone(), code: f.view.server.as_ref().map(|s| s.to_string()).unwrap_or_default(), error: None });
            });
        });
        ui.add_space(20.0);
        match (&f.view.broken, &f.guest) {
            (Some(e), _) => {
                say(ui, if f.can_host { "Belum bisa menerima koneksi" } else { "Jaringan belum siap" }, semi(18.0), i.text);
                ui.add_space(6.0);
                dim(ui, format!("{e}. Mencoba lagi otomatis."));
            }
            (_, Some(g)) => self.visitor(ui, f, g),
            _ if !f.can_host => {
                say(ui, &f.view.prefs.name, semi(18.0), i.text);
                ui.add_space(6.0);
                dim(ui, "Nama ini yang dilihat PC tujuan saat tersambung.");
                ui.add_space(18.0);
                hairline(ui);
                ui.add_space(18.0);
                dim(ui, format!("{HERE} bisa mengendalikan PC Windows. Mengendalikan {HERE} dari komputer lain belum tersedia."));
            }
            _ => self.credentials(ui, f),
        }
        if f.can_host { self.permissions(ui, f); }
        self.footer(ui, f);
    }

    fn permissions(&mut self, ui: &mut Ui, f: &Face) {
        ui.add_space(22.0);
        hairline(ui);
        ui.add_space(18.0);
        dim(ui, "Yang tersambung boleh");
        ui.add_space(8.0);
        if let Some(n) = segmented(ui, &["Mengendalikan", "Melihat saja"], !f.input as usize) { self.tell(|c| c.set_input_allowed(n == 0)); }
        ui.add_space(14.0);
        if toggle(ui, "Terima koneksi", f.open) { self.tell(|c| c.set_accepting(!f.open)); }
    }

    fn footer(&mut self, ui: &mut Ui, f: &Face) {
        let i = ink(ui);
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            let (color, text) = match (f.open, f.view.net) {
                (_, Net::Online) if !f.can_host => (i.good, "Bisa lewat internet dengan ID"),
                (false, _) if f.can_host => (i.dim, "Tidak menerima koneksi"),
                (_, Net::LanOnly) => (i.good, "Siap, hanya di jaringan lokal"),
                (_, Net::Online) => (i.good, "Siap, juga dari internet"),
                (_, Net::Connecting) => (i.warn, "Menghubungi server..."),
                (_, Net::Offline) => (i.warn, "Tanpa internet, jaringan lokal tetap jalan"),
            };
            let (color, text) = if f.view.broken.is_some() { (i.bad, "Ada gangguan") } else { (color, text) };
            ui.horizontal(|ui| { dot(ui, color); dim(ui, text); });
            if let Some(u) = f.view.update.as_ref().filter(|u| u.later) {
                ui.add_space(12.0);
                if button(ui, &format!("Perbarui ke {}", u.version), None, Kind::Quiet, vec2(ui.available_width(), 40.0), true).clicked() { self.tell(|c| c.postpone_update(false)); }
            }
        });
    }

    fn credentials(&mut self, ui: &mut Ui, f: &Face) {
        let i = ink(ui);
        let strong = if f.open { i.text } else { i.dim };
        let (label, value, size) = match f.view.id { Some(n) => ("ID", id::show(n), 32.0), None => ("Nama di jaringan ini", f.view.prefs.name.clone(), 22.0) };
        ui.horizontal(|ui| {
            dim(ui, label);
            // Dengan ID di bawahnya, nama PC cukup kecil di sisi kanan.
            if f.view.id.is_some() { ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.add(egui::Label::new(egui::RichText::new(&f.view.prefs.name).font(regular(13.0)).color(i.dim)).truncate())); }
        });
        ui.add_space(2.0);
        ui.add(egui::Label::new(egui::RichText::new(&value).font(semi(size)).color(strong)).truncate());
        ui.add_space(14.0);
        dim(ui, "PIN");
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            say(ui, spaced(&f.pin), semi(32.0), strong);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| if icon_button(ui, Icon::Refresh, "Buat PIN baru").clicked() { self.tell(Core::new_pin); });
        });
        ui.add_space(16.0);
        let done = self.copied.is_some_and(|t| t.elapsed() < Duration::from_millis(1600));
        let what = if f.view.id.is_some() { "Salin ID dan PIN" } else { "Salin nama dan PIN" };
        let (text, lead) = if done { ("Tersalin", Icon::Check) } else { (what, Icon::Copy) };
        if button(ui, text, Some(lead), Kind::Quiet, vec2(ui.available_width(), 40.0), true).clicked() {
            ui.ctx().copy_text(to_share(f.view.id, &f.view.prefs.name, &spaced(&f.pin)));
            self.copied = Some(Instant::now());
            ui.ctx().request_repaint_after(Duration::from_millis(1650));
        }
    }

    fn visitor(&mut self, ui: &mut Ui, f: &Face, g: &Visitor) {
        let i = ink(ui);
        ui.horizontal(|ui| { dot(ui, i.good); say(ui, "Sedang tersambung", regular(13.0), i.good); });
        ui.add_space(6.0);
        ui.add(egui::Label::new(egui::RichText::new(&g.name).font(semi(24.0)).color(i.text)).truncate());
        ui.add_space(4.0);
        dim(ui, if f.input { "Bisa memakai mouse dan keyboard PC ini." } else { "Hanya melihat layar PC ini." });
        ui.add_space(2.0);
        let s = g.since.as_secs();
        dim(ui, format!("{}, {:02}:{:02}", g.link, s / 60, s % 60));
        ui.add_space(16.0);
        if button(ui, "Putuskan", None, Kind::Danger, vec2(ui.available_width(), 40.0), true).clicked() { self.tell(Core::kick); }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    // ------------------------------------------------------------ PC lain

    fn others(&mut self, ui: &mut Ui, f: &Face) {
        let i = ink(ui);
        ui.set_max_width(ui.available_width().min(560.0));
        say(ui, "Kendalikan PC lain", semi(22.0), i.text);
        ui.add_space(16.0);
        let mut go = None;
        ui.horizontal(|ui| {
            let r = field(ui, &mut self.typed, "ID atau nama PC", ui.available_width() - 136.0);
            let (to, pin) = pasted(&self.typed);
            let ready = !to.is_empty();
            let enter = r.lost_focus() && ui.input(|k| k.key_pressed(Key::Enter));
            if (button(ui, "Sambungkan", None, Kind::Solid, vec2(128.0, 44.0), ready).clicked() || enter) && ready { go = Some((To::Typed(to), pin)); }
        });
        if let Some(n) = &f.view.note {
            ui.add_space(12.0);
            Frame::new().fill(i.side).corner_radius(8).inner_margin(Margin { left: 14, right: 6, top: 6, bottom: 6 }).show(ui, |ui| ui.horizontal(|ui| {
                ui.set_height(32.0);
                say(ui, n, regular(14.0), i.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| if icon_button(ui, Icon::Close, "Tutup pesan").clicked() { self.tell(Core::dismiss_note); });
            }));
        }
        ui.add_space(28.0);
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            say(ui, "Di jaringan ini", semi(14.0), i.text);
            ui.add_space(8.0);
            if f.view.lan.is_empty() { dim(ui, "Belum ada PC lain yang terlihat. Buka FalDesk di PC tujuan,\nlalu tunggu beberapa detik."); }
            for p in &f.view.lan {
                let sub = p.id.map_or_else(|| "Siap disambungkan".into(), id::show);
                if pc_row(ui, &p.name, &sub, true).clicked() { go = Some((To::Peer(p.clone()), None)); }
            }
            // Yang sudah tampil di atas tidak diulang.
            let old: Vec<_> = f.view.prefs.recent.iter().filter(|r| !f.view.lan.iter().any(|p| p.name == r.label || p.id.is_some_and(|n| id::show(n) == r.target))).collect();
            if !old.is_empty() {
                ui.add_space(24.0);
                say(ui, "Terakhir dipakai", semi(14.0), i.text);
                ui.add_space(8.0);
                for r in old {
                    let sub = if r.label == r.target { "" } else { &r.target };
                    if pc_row(ui, &r.label, sub, false).clicked() { go = Some((To::Typed(r.target.clone()), None)); }
                }
            }
        });
        if let Some((to, pin)) = go { self.ask(to, pin); }
    }

    // ------------------------------------------------------------ dialog

    fn pin_dialog(&mut self, ui: &Ui, f: &Face) {
        let Some(mut a) = self.ask.take() else { return };
        let busy = a.sent && f.view.join == Join::Busy;
        if a.sent {
            match &f.view.join {
                // Jendela sesi sudah terbuka.
                Join::Idle => { self.typed.clear(); return; }
                Join::Failed(m) => (a.sent, a.wrong, a.focus) = (false, Some(m.clone()), true),
                Join::Busy => {}
            }
        }
        let (mut close, mut send) = (false, std::mem::take(&mut a.send));
        let m = dialog("pin", ui, |ui| {
            let i = ink(ui);
            ui.set_width(342.0);
            say(ui, format!("Sambungkan ke {}", a.to.label()), semi(18.0), i.text);
            ui.add_space(6.0);
            dim(ui, "Masukkan PIN yang tampil di PC itu.");
            ui.add_space(20.0);
            let (before, wrong) = (a.pin.len(), a.wrong.is_some() && a.pin.is_empty());
            let r = pin_field(ui, &mut a.pin, !busy, wrong);
            if std::mem::take(&mut a.focus) { a.pin.clear(); r.request_focus(); }
            // Angka keenam langsung menyambungkan.
            send |= a.pin.len() == 6 && before < 6;
            ui.add_space(14.0);
            // Tinggi tetap, supaya tombol tidak melompat saat pesan muncul.
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), Layout::left_to_right(Align::Min), |ui| {
                ui.set_min_height(40.0);
                if busy { ui.add(egui::Spinner::new().size(16.0).color(i.dim)); dim(ui, "Menyambungkan..."); }
                else if let Some(w) = &a.wrong { ui.add(egui::Label::new(egui::RichText::new(w).font(regular(13.0)).color(i.bad)).wrap()); }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                close |= button(ui, "Batal", None, Kind::Quiet, vec2(167.0, 42.0), true).clicked();
                send |= button(ui, "Sambungkan", None, Kind::Solid, vec2(167.0, 42.0), a.pin.len() == 6 && !busy).clicked();
            });
        });
        if close || m { if a.sent { self.tell(Core::cancel); } return; }
        if send && !busy {
            (a.sent, a.wrong) = (true, None);
            self.tell(|c| c.connect(a.to.clone(), a.pin.clone()));
        }
        self.ask = Some(a);
    }

    fn settings(&mut self, ui: &Ui, f: &Face) {
        let Some(mut e) = self.edit.take() else { return };
        let (mut close, mut save, mut look) = (false, false, None);
        let m = dialog("pengaturan", ui, |ui| {
            let i = ink(ui);
            ui.set_width(420.0);
            ui.horizontal(|ui| {
                say(ui, "Pengaturan", semi(18.0), i.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| dim(ui, concat!("Versi ", env!("CARGO_PKG_VERSION"))));
            });
            ui.add_space(20.0);
            say(ui, format!("Nama {HERE}"), semi(13.5), i.text);
            ui.add_space(6.0);
            field(ui, &mut e.name, "Nama yang dilihat PC lain", ui.available_width());
            ui.add_space(18.0);
            // Versi yang dibagikan sudah membawa servernya sendiri.
            if store::built_in().is_none() || f.view.server != store::built_in() {
                say(ui, "Kode server", semi(13.5), i.text);
                ui.add_space(6.0);
                field(ui, &mut e.code, "Kosong = hanya jaringan lokal", ui.available_width());
                ui.add_space(6.0);
                dim(ui, "Untuk tersambung lewat internet. Didapat dari server FalDesk.");
                ui.add_space(18.0);
            }
            say(ui, "Tampilan", semi(13.5), i.text);
            ui.add_space(6.0);
            const LOOKS: [Look; 3] = [Look::System, Look::Light, Look::Dark];
            look = segmented(ui, &["Ikuti sistem", "Terang", "Gelap"], LOOKS.iter().position(|l| *l == f.view.prefs.look).unwrap_or(0)).map(|n| LOOKS[n]);
            #[cfg(windows)]
            if f.view.prefs.portable {
                ui.add_space(18.0);
                say(ui, "Pemasangan", semi(13.5), i.text);
                ui.add_space(6.0);
                if button(ui, "Pasang di PC ini", None, Kind::Quiet, vec2(ui.available_width(), 42.0), true).clicked() {
                    if let Err(x) = crate::install::again(Some("--setup")) { e.error = Some(format!("{x:#}")); }
                }
            }
            ui.add_space(14.0);
            if let Some(m) = &e.error { say(ui, m, regular(13.0), i.bad); ui.add_space(10.0); }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                close |= button(ui, "Batal", None, Kind::Quiet, vec2(206.0, 42.0), true).clicked();
                save |= button(ui, "Simpan", None, Kind::Solid, vec2(206.0, 42.0), true).clicked();
            });
        });
        if let Some(l) = look { theme::set_look(ui.ctx(), l); self.tell(|c| c.set_look(l)); }
        if save {
            match self.core.as_ref().map(|c| c.apply(&e.name, &e.code)) { Ok(Err(x)) => e.error = Some(format!("{x:#}")), _ => close = true }
        }
        if !(close || m) { self.edit = Some(e); }
    }

    fn leave_dialog(&mut self, ui: &Ui, f: &Face) {
        if !self.leaving { return; }
        let (mut stay, mut go) = (false, false);
        let m = dialog("tutup", ui, |ui| {
            let i = ink(ui);
            ui.set_width(342.0);
            say(ui, "Tutup FalDesk?", semi(18.0), i.text);
            ui.add_space(6.0);
            let what = match (&f.guest, f.view.sessions) {
                (Some(g), 0) => format!("{} masih tersambung ke PC ini dan akan terputus.", g.name),
                (None, _) => "Sesi yang sedang terbuka akan berakhir.".into(),
                (Some(g), _) => format!("Sesi yang terbuka akan berakhir, dan {} akan terputus.", g.name),
            };
            ui.add(egui::Label::new(egui::RichText::new(what).font(regular(14.0)).color(i.dim)).wrap());
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                stay |= button(ui, "Tetap buka", None, Kind::Quiet, vec2(167.0, 42.0), true).clicked();
                go |= button(ui, "Tutup", None, Kind::Danger, vec2(167.0, 42.0), true).clicked();
            });
        });
        if go { ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close); } else if stay || m { self.leaving = false; }
    }

    /// Tidak muncul di tengah sesi atau selagi mengisi sesuatu.
    fn update_dialog(&mut self, ui: &Ui, f: &Face) {
        let Some(u) = f.view.update.as_ref().filter(|u| !u.later) else { return };
        if u.step == Step::Done { return ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close); }
        let waiting = matches!(u.step, Step::Offered | Step::Failed(_));
        if waiting && (f.guest.is_some() || f.view.sessions > 0 || self.ask.is_some() || self.edit.is_some()) { return; }
        let (mut later, mut go) = (false, false);
        let m = dialog("pembaruan", ui, |ui| {
            let i = ink(ui);
            ui.set_width(342.0);
            say(ui, format!("FalDesk {} tersedia", u.version), semi(18.0), i.text);
            ui.add_space(6.0);
            let (text, color) = match &u.step {
                Step::Getting(p) => (format!("Mengunduh, {p}%"), i.dim),
                Step::Installing | Step::Done if cfg!(windows) => ("Memasang. Jawab Ya bila Windows meminta izin.".into(), i.dim),
                Step::Installing | Step::Done => ("Memasang...".into(), i.dim),
                Step::Failed(m) => (m.clone(), i.bad),
                Step::Offered => (format!("Yang terpasang versi {}. FalDesk akan tertutup sebentar, lalu terbuka lagi.", crate::update::VERSION), i.dim),
            };
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 44.0), Layout::top_down(Align::Min), |ui| {
                ui.set_min_height(44.0);
                ui.add(egui::Label::new(egui::RichText::new(text).font(regular(14.0)).color(color)).wrap());
                if let Step::Getting(p) = u.step {
                    ui.add_space(8.0);
                    ui.add(egui::ProgressBar::new(p as f32 / 100.0).desired_height(6.0).fill(i.good));
                }
            });
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                later |= button(ui, "Nanti", None, Kind::Quiet, vec2(167.0, 42.0), waiting).clicked();
                go |= button(ui, if matches!(u.step, Step::Failed(_)) { "Coba lagi" } else { "Perbarui" }, None, Kind::Solid, vec2(167.0, 42.0), waiting).clicked();
            });
        });
        if go { self.tell(Core::install_update); } else if waiting && (later || m) { self.tell(|c| c.postpone_update(true)); }
    }

    fn draw(&mut self, ui: &mut Ui, f: &Face) {
        let i = ink(ui);
        Panel::left("pc-ini").resizable(false).exact_size(312.0).show_separator_line(false)
            .frame(Frame::new().fill(i.side).inner_margin(Margin { left: 24, right: 24, top: 18, bottom: 20 })).show(ui, |ui| self.mine(ui, f));
        CentralPanel::default().frame(Frame::new().fill(i.bg).inner_margin(Margin { left: 36, right: 36, top: 22, bottom: 16 })).show(ui, |ui| self.others(ui, f));
        self.pin_dialog(ui, f);
        self.settings(ui, f);
        self.leave_dialog(ui, f);
        self.update_dialog(ui, f);
    }
}

/// `true` bila ditutup dengan Esc atau klik di luar.
fn dialog(id: &str, ui: &Ui, add: impl FnOnce(&mut Ui)) -> bool {
    let i = ink(ui);
    let frame = Frame::new().fill(i.bg).corner_radius(14).inner_margin(28).stroke(egui::Stroke::new(1.0, i.line));
    Modal::new(Id::unique(id)).backdrop_color(Color32::from_black_alpha(110)).frame(frame).show(ui.ctx(), add).should_close()
}

fn spaced(pin: &str) -> String { if pin.len() == 6 { format!("{} {}", &pin[..3], &pin[3..]) } else { pin.into() } }

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        #[cfg(debug_assertions)]
        if let Some(mut s) = self.shots.take() { s.step(self, ui); self.shots = Some(s); return; }
        let f = match &self.core { Ok(c) => Face::of(c), Err(e) => Face::broken(e) };
        let active = f.guest.is_some() || f.view.sessions > 0;
        // Penutupan kedua datang dari tombol "Tutup" di dialog.
        if ui.input(|k| k.viewport().close_requested()) && active && !self.leaving {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.leaving = true;
        }
        self.leaving &= active;
        self.draw(ui, &f);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) { self.tell(Core::stop); }
}
