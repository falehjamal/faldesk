//! Jendela utama: kiri PC ini, kanan PC yang mau dikendalikan.
mod icons;
mod parts;
#[cfg(windows)]
pub mod setup;
#[cfg(debug_assertions)]
mod shots;
mod theme;
#[cfg(windows)]
mod tray;

use crate::control::{Answer, Request, Source};
use crate::core::{Check, Core, Join, Net, Step, To, View};
use crate::files::Move;
use crate::words::{pasted, to_share};
use crate::store::{self, Look, Prefs};
use crate::trust::Known;
use crate::viewer::Pass;
use anyhow::{Result, anyhow};
use eframe::egui::{self, Align, CentralPanel, Color32, Frame, Id, Key, Layout, Margin, Modal, Panel, ScrollArea, Ui, vec2};
use parts::{Kind, Pick, button, dim, dot, field, hairline, icon_button, pc_row, pin_field, say, segmented, toggle};
use icons::Icon;
use rf_media::permit;
use rf_net::Route;
use rf_proto::id;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::{OnceLock, atomic::Ordering::Relaxed};
use std::time::{Duration, Instant};
use theme::{ink, regular, semi};

pub const TAGLINE: &str = "Lightweight. Fast. Reliable.";
const ICON: &[u8] = include_bytes!("../../assets/icon-128.rgba");

/// Hanya satu yang boleh terbuka. Build pengembangan bisa berdampingan dengan
/// yang sedang dipakai lewat `RF_ALONE`.
pub fn instance() -> &'static str { if cfg!(debug_assertions) && std::env::var_os("RF_ALONE").is_some() { "FalDesk uji" } else { "FalDesk" } }

/// `quiet`: mulai tanpa jendela, bila ikon bakinya ada.
pub fn run(quiet: bool) -> Result<()> {
    rf_media::init_process();
    // Memotret contoh boleh berdampingan dengan aplikasi yang sedang dipakai.
    let demo = cfg!(debug_assertions) && std::env::var_os("RF_SHOTS").is_some();
    if !demo && !rf_media::window::first_instance(instance(), !quiet) { return Ok(()); }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title(instance()).with_inner_size([880.0, 580.0]).with_min_inner_size([760.0, 540.0]).with_icon(window_icon()),
        centered: true,
        ..Default::default()
    };
    eframe::run_native("FalDesk", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx, quiet))))).map_err(|e| anyhow!("{e}"))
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
struct Face {
    view: View, pin: String, open: bool, input: bool, guest: Option<Visitor>, known: Vec<Known>,
    /// Izin macOS atau Wayland yang belum diberikan: melihat layar, serta memakai mouse dan keyboard.
    blind: bool, mute: bool,
    /// Yang menunggu jawaban di sini. Di Windows ditampilkan `tray`, di luar jendela.
    request: Option<Request>,
}

/// `at`: sejak kapan; `saved`: bisa masuk lagi tanpa PIN; `moves`: file yang berpindah; `takes`: bisa ditawari file.
#[derive(Clone)]
struct Visitor { name: String, at: Instant, link: String, saved: bool, moves: Vec<Move>, takes: bool }

impl Visitor {
    fn of(core: &Core) -> Option<Self> {
        core.guest().map(|g| Self {
            at: g.since, saved: core.knows(&g), moves: core.moves(&g), takes: core.can_give(&g),
            link: g.path().map_or_else(|| "...".into(), |p| format!("{}, {} ms", p.route, p.rtt.as_millis().max(1))),
            name: g.name,
        })
    }

    fn detail(&self) -> String { let s = self.at.elapsed().as_secs(); format!("{}, {:02}:{:02}", self.link, s / 60, s % 60) }
}

impl Face {
    fn of(core: &Core) -> Self {
        Self {
            view: core.view(), pin: core.pin(), open: core.accepting(), input: core.input_allowed(), guest: Visitor::of(core), known: core.known(),
            blind: !permit::screen(), mute: !permit::input(), request: if cfg!(windows) { None } else { core.request() },
        }
    }

    /// Saat pengendali gagal dimulai: hanya pesan kesalahannya.
    fn broken(e: &str) -> Self {
        let view = View { prefs: Prefs::load(), server: None, id: None, net: Net::LanOnly, lan: vec![], join: Join::Idle, waking: false, note: None, broken: Some(e.into()), sessions: 0, update: None, check: Check::Idle, helper: Default::default() };
        Self { view, pin: "------".into(), open: false, input: false, guest: None, known: vec![], blind: false, mute: false, request: None }
    }
}

/// Isi permintaan izin, untuk orang di komputer ini.
fn wants(r: &Request, input: bool) -> String {
    let what = if input { "Ingin mengendalikan" } else { "Ingin melihat layar" };
    let from = match r.route { Some(Route::Lan) => ", dari jaringan yang sama", Some(_) => ", lewat internet", None => "" };
    format!("{what} {HERE}{from}. Izinkan hanya bila Anda mengenalnya.")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way { Pin, /** Orang di sana yang mengizinkan. */ Consent, /** Login yang tersimpan. */ Login }

/// `send`: tidak ada lagi yang perlu diisi, jadi langsung disambungkan.
struct Ask { to: To, way: Way, pin: String, save: bool, send: bool, sent: bool, wrong: Option<String>, focus: bool }
struct Edit { name: String, code: String, error: Option<String> }

struct App {
    core: Result<Arc<Core>, String>,
    typed: String,
    ask: Option<Ask>,
    edit: Option<Edit>,
    copied: Option<Instant>,
    logo: egui::TextureHandle,
    /// Dialog "masih ada sesi" saat FalDesk mau berhenti.
    leaving: bool,
    /// Versi baru yang jendelanya sudah dimunculkan.
    announced: Option<String>,
    /// Sudah pasti berhenti: penutupan jendela tidak dicegah lagi.
    quitting: bool,
    /// Permintaan izin yang jendelanya sudah dimunculkan dan sejak kapan, serta pilihan "selalu izinkan"-nya.
    asked: (u64, Instant),
    always: bool,
    #[cfg(windows)]
    desk: Arc<OnceLock<rf_media::desk::Desk>>,
    #[cfg(windows)]
    wish: Arc<tray::Wish>,
    #[cfg(debug_assertions)]
    shots: Option<shots::Shots>,
}

impl App {
    fn new(ctx: &egui::Context, quiet: bool) -> Self {
        theme::install(ctx);
        #[cfg(debug_assertions)]
        let shots = shots::Shots::from_env();
        #[cfg(debug_assertions)]
        let skip = shots.is_some();
        #[cfg(not(debug_assertions))]
        let skip = false;
        #[cfg(windows)]
        let (desk, wish) = (Arc::<OnceLock<rf_media::desk::Desk>>::default(), Arc::default());
        let c = ctx.clone();
        #[cfg(windows)]
        let d = desk.clone();
        let wake = move || {
            c.request_repaint();
            #[cfg(windows)]
            if let Some(d) = d.get() { d.refresh(); }
        };
        let core = if skip { Err("contoh".into()) } else { Core::start(Source::Screen(0), wake).map(Arc::new).map_err(|e| format!("{e:#}")) };
        // Tanpa ikon baki, menutup jendela tetap berarti berhenti.
        #[cfg(windows)]
        if let Ok(core) = &core { match tray::start(instance(), core, ctx, &wish) { Ok(t) => { let _ = desk.set(t); } Err(e) => tracing::warn!("ikon baki: {e:#}") } }
        #[cfg(windows)]
        if quiet && desk.get().is_some() { ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false)); }
        #[cfg(target_os = "linux")]
        {
            let c = ctx.clone();
            rf_media::window::when_opened(move || { for v in [egui::ViewportCommand::Minimized(false), egui::ViewportCommand::Focus] { c.send_viewport_cmd(v); } c.request_repaint(); });
        }
        #[cfg(not(windows))]
        let _ = quiet;
        #[cfg(not(windows))]
        if let Ok(core) = &core { core.can_show_requests(); }
        if let Ok(core) = &core { theme::set_look(ctx, core.view().prefs.look); }
        Self { core, typed: String::new(), ask: None, edit: None, copied: None, logo: logo(ctx), leaving: false, announced: None, quitting: false, asked: (0, Instant::now()), always: false, #[cfg(windows)] desk, #[cfg(windows)] wish, #[cfg(debug_assertions)] shots }
    }

    fn tell(&self, f: impl FnOnce(&Core)) { if let Ok(c) = &self.core { f(c); } }

    fn ask(&mut self, to: To, pin: Option<String>, prefs: &Prefs) {
        let login = match &to { To::Peer(p) => prefs.has_login(p.addr.id), To::Typed(t) => prefs.has_login_at(t) };
        let way = if login && pin.is_none() { Way::Login } else { Way::Pin };
        self.ask = Some(Ask { to, way, send: pin.is_some() || way == Way::Login, focus: pin.is_none(), pin: pin.unwrap_or_default(), save: false, sent: false, wrong: None });
    }

    /// Berhenti sungguhan, bukan hanya menyembunyikan jendela.
    fn quit(&mut self, ctx: &egui::Context) { self.quitting = true; ctx.send_viewport_cmd(egui::ViewportCommand::Close); }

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
                say(ui, "Belum bisa menerima koneksi", semi(18.0), i.text);
                ui.add_space(6.0);
                dim(ui, format!("{e}. Mencoba lagi otomatis."));
            }
            (_, Some(g)) => self.visitor(ui, f, g),
            _ if f.blind => self.blind(ui),
            _ => self.credentials(ui, f),
        }
        self.permissions(ui, f);
        self.footer(ui, f);
    }

    /// macOS belum mengizinkan layarnya dilihat, jadi ID dan PIN belum ada gunanya.
    fn blind(&self, ui: &mut Ui) {
        if cfg!(target_os = "linux") {
            say(ui, "Belum bisa dikendalikan", semi(18.0), ink(ui).text);
            ui.add_space(6.0);
            self.wayland(ui);
            return;
        }
        say(ui, "Perlu izin dari macOS", semi(18.0), ink(ui).text);
        ui.add_space(6.0);
        dim(ui, format!("Supaya {HERE} bisa dikendalikan, izinkan FalDesk di Perekaman Layar. Mengendalikan komputer lain sudah bisa tanpa ini."));
        ui.add_space(16.0);
        if button(ui, "Izinkan Perekaman Layar", None, Kind::Solid, vec2(ui.available_width(), 40.0), true).clicked() { permit::ask_screen(); }
        ui.add_space(8.0);
        dim(ui, "Setelah diizinkan, tutup lalu buka lagi FalDesk.");
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    /// Wayland meminta orang di komputer ini mengizinkannya, sekali saja.
    #[cfg(target_os = "linux")]
    fn wayland(&self, ui: &mut Ui) {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        if !permit::possible() {
            dim(ui, format!("Desktop Wayland di {HERE} tidak menyediakan cara untuk dikendalikan dari jauh. Pakai GNOME atau KDE Plasma, atau pilih sesi Xorg atau X11 di layar login. Mengendalikan komputer lain sudah bisa."));
            return;
        }
        dim(ui, format!("Supaya {HERE} bisa dikendalikan, desktopnya perlu mengizinkan FalDesk. Cukup sekali, lalu diingat. Mengendalikan komputer lain sudah bisa tanpa ini."));
        ui.add_space(16.0);
        if button(ui, "Izinkan", None, Kind::Solid, vec2(ui.available_width(), 40.0), true).clicked() { permit::ask_screen(); }
        ui.add_space(8.0);
        dim(ui, "Di dialog yang muncul, nyalakan \"Allow Remote Interaction\" dan \"Remember This Selection\" atau yang serupa, pilih layarnya, lalu setujui.");
    }
    #[cfg(not(target_os = "linux"))]
    fn wayland(&self, _: &mut Ui) {}

    fn permissions(&mut self, ui: &mut Ui, f: &Face) {
        ui.add_space(22.0);
        hairline(ui);
        ui.add_space(18.0);
        dim(ui, "Yang tersambung boleh");
        ui.add_space(8.0);
        if let Some(n) = segmented(ui, &["Mengendalikan", "Melihat saja"], !f.input as usize) { self.tell(|c| c.set_input_allowed(n == 0)); }
        if f.mute && f.input && !f.blind {
            ui.add_space(10.0);
            dim(ui, if cfg!(target_os = "linux") { "Desktop ini hanya mengizinkan layarnya dilihat, belum mouse dan keyboard." } else { "Mouse dan keyboard menunggu izin Aksesibilitas." });
            ui.add_space(6.0);
            if button(ui, if cfg!(target_os = "linux") { "Izinkan mengendalikan" } else { "Izinkan Aksesibilitas" }, None, Kind::Quiet, vec2(ui.available_width(), 40.0), true).clicked() { permit::ask_input(); }
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        ui.add_space(14.0);
        if toggle(ui, "Terima koneksi", f.open) { self.tell(|c| c.set_accepting(!f.open)); }
    }

    fn footer(&mut self, ui: &mut Ui, f: &Face) {
        let i = ink(ui);
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            let (color, text) = match (f.open, f.view.net) {
                (false, _) => (i.dim, "Tidak menerima koneksi"),
                _ if f.blind => (i.warn, "Belum bisa dikendalikan"),
                (_, Net::LanOnly) => (i.good, "Siap, hanya di jaringan lokal"),
                (_, Net::Online) => (i.good, "Siap, juga dari internet"),
                (_, Net::Connecting) => (i.warn, "Menghubungi server..."),
                (_, Net::Offline) => (i.warn, "Tanpa internet, jaringan lokal tetap jalan"),
            };
            let (color, text) = if f.view.broken.is_some() { (i.bad, "Ada gangguan") } else { (color, text) };
            ui.horizontal(|ui| { dot(ui, color); dim(ui, text); });
            if let Some(u) = f.view.update.as_ref().filter(|u| u.later) {
                ui.add_space(12.0);
                if button(ui, &format!("Perbarui ke {}", u.version), None, Kind::Quiet, vec2(ui.available_width(), 40.0), true).clicked() { self.tell(Core::show_update); }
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
        // Selama ada file, tempatnya untuk progresnya.
        if !g.moves.is_empty() {} else if f.input { dim(ui, format!("Bisa memakai mouse{}, serta mengirim dan mengambil file.", if f.view.prefs.clip { ", keyboard, dan clipboard" } else { " dan keyboard" })); } else { dim(ui, format!("Hanya melihat layar {HERE}.")); }
        ui.add_space(2.0);
        dim(ui, g.detail());
        if g.saved && g.moves.is_empty() { ui.add_space(2.0); dim(ui, "Bisa masuk lagi tanpa PIN."); }
        for m in &g.moves { self.moving(ui, m); }
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let w = if g.takes { (ui.available_width() - 8.0) / 2.0 } else { ui.available_width() };
            if g.takes && button(ui, "Kirim file", None, Kind::Quiet, vec2(w, 40.0), true).clicked() { self.tell(Core::pick_to_give); }
            if button(ui, "Putuskan", None, Kind::Danger, vec2(w, 40.0), true).clicked() { self.tell(Core::kick); }
        });
        let busy = g.moves.iter().any(|m| m.part.is_some());
        ui.ctx().request_repaint_after(Duration::from_millis(if busy { 250 } else { 1000 }));
    }

    /// Satu kiriman: namanya, batang progres, lalu ukuran dan sisa waktunya.
    fn moving(&self, ui: &mut Ui, m: &Move) {
        let i = ink(ui);
        ui.add_space(8.0);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 20.0), Layout::right_to_left(Align::Center), |ui| {
            if m.stop && icon_button(ui, Icon::Close, "Batalkan kiriman").clicked() { self.tell(Core::withdraw); }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(egui::RichText::new(&m.title).font(regular(13.0)).color(i.text)).truncate()));
        });
        if let Some(p) = m.part { ui.add_space(4.0); ui.add(egui::ProgressBar::new(p).desired_height(4.0).fill(i.good)); }
        if !m.detail.is_empty() { ui.add_space(2.0); ui.add(egui::Label::new(egui::RichText::new(&m.detail).font(regular(12.0)).color(i.dim)).truncate()); }
    }

    /// File yang diseret ke jendela ini ditawarkan ke tamu.
    fn drops(&self, ui: &Ui, f: &Face) {
        let Some(g) = f.guest.as_ref().filter(|g| g.takes) else { return };
        let (over, dropped): (bool, Vec<_>) = ui.input(|k| (!k.raw.hovered_files.is_empty(), k.raw.dropped_files.iter().map(|d| d.path().to_path_buf()).collect()));
        if !dropped.is_empty() { self.tell(|c| c.give(dropped)); }
        if !over { return; }
        let (i, all) = (ink(ui), ui.ctx().content_rect());
        let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("seret")));
        p.rect_filled(all, 0, i.bg.gamma_multiply(0.92));
        p.text(all.center(), egui::Align2::CENTER_CENTER, format!("Lepaskan untuk mengirim ke {}", g.name), semi(22.0), i.text);
    }

    // ------------------------------------------------------------ PC lain

    fn others(&mut self, ui: &mut Ui, f: &Face) {
        let i = ink(ui);
        ui.set_max_width(ui.available_width().min(560.0));
        say(ui, "Kendalikan PC lain", semi(22.0), i.text);
        ui.add_space(16.0);
        let (mut go, mut forget) = (None, None);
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
                match pc_row(ui, &p.name, &sub, true, f.view.prefs.has_login(p.addr.id)) { Some(Pick::Open) => go = Some((To::Peer(p.clone()), None)), Some(Pick::Forget) => forget = Some(p.addr.id), None => {} }
            }
            // Yang sudah tampil di atas tidak diulang.
            let old: Vec<_> = f.view.prefs.recent.iter().filter(|r| !f.view.lan.iter().any(|p| p.name == r.label || r.key == Some(p.addr.id) || p.id.is_some_and(|n| id::show(n) == r.target))).collect();
            if !old.is_empty() {
                ui.add_space(24.0);
                say(ui, "Terakhir dipakai", semi(14.0), i.text);
                ui.add_space(8.0);
                for r in old {
                    let sub = if r.label == r.target { "" } else { &r.target };
                    match pc_row(ui, &r.label, sub, false, r.key.is_some()) { Some(Pick::Open) => go = Some((To::Typed(r.target.clone()), None)), Some(Pick::Forget) => forget = r.key, None => {} }
                }
            }
        });
        if let Some((to, pin)) = go { self.ask(to, pin, &f.view.prefs); }
        if let Some(k) = forget { self.tell(|c| c.forget_login(k)); }
    }

    // ------------------------------------------------------------ dialog

    fn pin_dialog(&mut self, ui: &Ui, f: &Face) {
        let Some(mut a) = self.ask.take() else { return };
        let busy = a.sent && f.view.join == Join::Busy;
        if a.sent {
            match &f.view.join {
                // Jendela sesi sudah terbuka.
                Join::Idle => { self.typed.clear(); return; }
                Join::Failed(m) => (a.sent, a.wrong, a.focus) = (false, Some(m.clone()), a.way == Way::Pin),
                Join::NeedPin(m) => (a.sent, a.wrong, a.focus, a.way) = (false, Some(m.clone()), true, Way::Pin),
                Join::Busy => {}
            }
        }
        // Permintaan yang ditolak kembali ke PIN, tempat tombol "Minta izin" berada.
        if a.way == Way::Consent && !busy && !a.send { a.way = Way::Pin; }
        let (mut close, mut send, mut consent) = (false, std::mem::take(&mut a.send), false);
        let m = dialog("pin", ui, |ui| {
            let i = ink(ui);
            ui.set_width(342.0);
            say(ui, format!("Sambungkan ke {}", a.to.label()), semi(18.0), i.text);
            ui.add_space(6.0);
            dim(ui, match a.way { Way::Pin => "Masukkan PIN yang tampil di PC itu.", Way::Consent => "Minta orang di PC itu memilih Izinkan.", Way::Login => "Memakai login yang tersimpan." });
            if a.way == Way::Pin {
                ui.add_space(12.0);
                // Di atas PIN, karena angka keenam langsung menyambungkan.
                if toggle(ui, "Simpan login, lain kali tanpa PIN", a.save) && !busy { a.save = !a.save; }
                ui.add_space(12.0);
                let (before, wrong) = (a.pin.len(), a.wrong.is_some() && a.pin.is_empty());
                let r = pin_field(ui, &mut a.pin, !busy, wrong);
                if std::mem::take(&mut a.focus) { a.pin.clear(); r.request_focus(); }
                send |= a.pin.len() == 6 && before < 6;
            }
            ui.add_space(14.0);
            // Tinggi tetap, supaya tombol tidak melompat saat pesan muncul.
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), Layout::left_to_right(Align::Min), |ui| {
                ui.set_min_height(40.0);
                if busy || send { ui.add(egui::Spinner::new().size(16.0).color(i.dim)); dim(ui, if a.way == Way::Consent { "Menunggu persetujuan..." } else if f.view.waking { "Tidak menjawab. Membangunkan PC itu..." } else { "Menyambungkan..." }); }
                else if let Some(w) = &a.wrong { ui.add(egui::Label::new(egui::RichText::new(w).font(regular(13.0)).color(i.bad)).wrap()); }
            });
            ui.add_space(8.0);
            if a.way == Way::Consent { close |= button(ui, "Batal", None, Kind::Quiet, vec2(342.0, 42.0), true).clicked(); return; }
            ui.horizontal(|ui| {
                close |= button(ui, "Batal", None, Kind::Quiet, vec2(167.0, 42.0), true).clicked();
                let (label, ready) = if a.way == Way::Login { ("Coba lagi", true) } else { ("Sambungkan", a.pin.len() == 6) };
                send |= button(ui, label, None, Kind::Solid, vec2(167.0, 42.0), ready && !busy).clicked();
            });
            if a.way == Way::Pin {
                ui.add_space(8.0);
                consent = button(ui, "Minta izin tanpa PIN", None, Kind::Quiet, vec2(342.0, 42.0), !busy).clicked();
            }
        });
        if close || m { if a.sent { self.tell(Core::cancel); } return; }
        if consent { (a.way, send) = (Way::Consent, true); }
        if send && !busy {
            (a.sent, a.wrong) = (true, None);
            let pass = match a.way { Way::Pin => Pass::Pin { pin: a.pin.clone(), save: a.save }, Way::Consent => Pass::Ask, Way::Login => Pass::Saved };
            self.tell(|c| c.connect(a.to.clone(), pass));
        }
        self.ask = Some(a);
    }

    fn settings(&mut self, ui: &Ui, f: &Face) {
        let Some(mut e) = self.edit.take() else { return };
        let (mut close, mut save, mut look) = (false, false, None);
        // Di jendela yang pendek, isinya digulir dan tombolnya tetap terlihat.
        let room = ui.ctx().content_rect().height() - 210.0;
        let m = dialog("pengaturan", ui, |ui| {
            let i = ink(ui);
            ui.set_width(420.0);
            ui.horizontal(|ui| {
                say(ui, "Pengaturan", semi(18.0), i.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| dim(ui, concat!("Versi ", env!("CARGO_PKG_VERSION"))));
            });
            ui.add_space(20.0);
            // Batang gulirnya di samping isian, bukan di atasnya.
            ui.spacing_mut().scroll.floating_allocated_width = 12.0;
            ScrollArea::vertical().max_height(room).show(ui, |ui| {
            say(ui, format!("Nama {HERE}"), semi(13.5), i.text);
            ui.add_space(6.0);
            field(ui, &mut e.name, "Nama yang dilihat PC lain", ui.available_width());
            ui.add_space(18.0);
            self.updates(ui, f);
            ui.add_space(18.0);
            say(ui, "Tetap siap", semi(13.5), i.text);
            ui.add_space(4.0);
            let ready = f.view.prefs.ready;
            if toggle(ui, &format!("{HERE} tidak tidur selama tercolok listrik"), ready) { self.tell(|c| c.set_ready(!ready)); }
            ui.add_space(4.0);
            dim(ui, "Supaya selalu bisa dihubungi. Layarnya tetap boleh mati.");
            #[cfg(windows)]
            self.unattended(ui, f);
            ui.add_space(18.0);
            say(ui, "Salin-tempel", semi(13.5), i.text);
            ui.add_space(4.0);
            let clip = f.view.prefs.clip;
            if toggle(ui, "Berbagi clipboard selama sesi", clip) { self.tell(|c| c.set_clip(!clip)); }
            ui.add_space(4.0);
            dim(ui, "Teks dan gambar, hanya dengan yang boleh mengendalikan.");
            ui.add_space(18.0);
            if rf_media::cover::possible() {
                say(ui, "Layar hitam", semi(13.5), i.text);
                ui.add_space(4.0);
                let dark = f.view.prefs.dark;
                if toggle(ui, &format!("Yang mengendalikan boleh menghitamkan layar {HERE}"), dark) { self.tell(|c| c.set_dark_allowed(!dark)); }
                ui.add_space(4.0);
                dim(ui, "Untuk mengambil alih di sini, tekan Windows+L.");
                ui.add_space(18.0);
            }
            // Versi yang dibagikan sudah membawa servernya sendiri.
            if store::built_in().is_none() || f.view.server != store::built_in() {
                say(ui, "Kode server", semi(13.5), i.text);
                ui.add_space(6.0);
                field(ui, &mut e.code, "Kosong = hanya jaringan lokal", ui.available_width());
                ui.add_space(6.0);
                dim(ui, "Untuk tersambung lewat internet. Didapat dari server FalDesk.");
                ui.add_space(18.0);
            }
            self.no_pin(ui, f);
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
            });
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

    /// Memeriksa versi baru, dan apakah yang ditemukan ditawarkan lewat dialog.
    fn updates(&self, ui: &mut Ui, f: &Face) {
        let i = ink(ui);
        say(ui, "Pembaruan", semi(13.5), i.text);
        ui.add_space(6.0);
        let size = vec2(ui.available_width(), 42.0);
        if let Some(u) = &f.view.update {
            if button(ui, &format!("Perbarui ke {}", u.version), None, Kind::Solid, size, true).clicked() { self.tell(Core::show_update); }
        } else {
            let busy = f.view.check == Check::Busy;
            if button(ui, if busy { "Memeriksa..." } else { "Cek pembaruan" }, None, Kind::Quiet, size, !busy).clicked() { self.tell(Core::check_update); }
            match f.view.check {
                Check::Latest => { ui.add_space(4.0); say(ui, "FalDesk sudah versi terbaru.", regular(13.0), i.good); }
                Check::Failed => { ui.add_space(4.0); say(ui, "Tidak bisa memeriksa. Periksa koneksi internet.", regular(13.0), i.bad); }
                Check::Idle | Check::Busy => {}
            }
        }
        ui.add_space(8.0);
        let quiet = f.view.prefs.quiet_updates;
        if toggle(ui, "Beri tahu bila ada versi baru", !quiet) { self.tell(|c| c.set_quiet_updates(!quiet)); }
    }

    /// Tetap bisa dihubungi setelah PC ini dinyalakan ulang atau terkunci.
    #[cfg(windows)]
    fn unattended(&self, ui: &mut Ui, f: &Face) {
        use crate::{core::Helper, install, service};
        ui.add_space(12.0);
        let auto = install::starts_by_itself();
        if toggle(ui, "Buka sendiri saat Windows dinyalakan", auto) { if let Err(e) = install::start_by_itself(!auto) { tracing::warn!("{e:#}"); } }
        if cfg!(soft) || !install::installed().unwrap_or(false) { return; }
        ui.add_space(12.0);
        let on = service::data_dir().is_some_and(|d| store::data_dir().is_ok_and(|mine| mine == d));
        if toggle(ui, "Bisa dikendalikan saat terkunci", on) { self.tell(|c| c.set_helped(!on)); }
        ui.add_space(4.0);
        match &f.view.helper {
            Helper::Idle => dim(ui, "Juga di layar login. Perlu izin administrator."),
            Helper::Busy => dim(ui, "Jawab Ya bila Windows meminta izin."),
            Helper::Failed(m) => say(ui, m, regular(13.0), ink(ui).bad),
        };
    }

    /// Siapa saja yang boleh masuk ke PC ini tanpa PIN. Berlaku seketika.
    fn no_pin(&self, ui: &mut Ui, f: &Face) {
        let i = ink(ui);
        say(ui, "Masuk tanpa PIN", semi(13.5), i.text);
        ui.add_space(4.0);
        let asks = !f.view.prefs.pin_only;
        if toggle(ui, "PC lain boleh meminta izin", asks) { self.tell(|c| c.set_pin_only(asks)); }
        ui.add_space(4.0);
        dim(ui, if f.known.is_empty() { "Belum ada PC yang loginnya tersimpan di sini." } else { "Selalu boleh masuk ke PC ini:" });
        for k in &f.known {
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, Icon::Close, &format!("Hapus login {}", k.name)).clicked() { self.tell(|c| c.forget_guest(k.key)); }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(egui::RichText::new(&k.name).font(regular(14.0)).color(i.text)).truncate()));
            });
        }
        ui.add_space(18.0);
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
                (None, 0) => format!("{HERE} tidak bisa dikendalikan lagi sampai FalDesk dibuka. Kecilkan saja supaya tetap siap."),
                (Some(g), 0) => format!("{} masih tersambung ke PC ini dan akan terputus.", g.name),
                (None, _) => "Sesi yang sedang terbuka akan berakhir.".into(),
                (Some(g), _) => format!("Sesi yang terbuka akan berakhir, dan {} akan terputus.", g.name),
            };
            ui.add(egui::Label::new(egui::RichText::new(what).font(regular(14.0)).color(i.dim)).wrap());
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                stay |= button(ui, if cfg!(target_os = "linux") { "Kecilkan" } else { "Tetap buka" }, None, Kind::Quiet, vec2(167.0, 42.0), true).clicked();
                go |= button(ui, "Tutup", None, Kind::Danger, vec2(167.0, 42.0), true).clicked();
            });
        });
        if go { self.quit(ui.ctx()); } else if stay || m { self.leaving = false; }
        if stay && cfg!(target_os = "linux") { ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true)); }
    }

    /// Tidak bisa ditutup tanpa menjawab; yang meminta sedang menunggu.
    fn request_dialog(&mut self, ui: &Ui, f: &Face) {
        let Some(r) = &f.request else { return };
        let mut answer = None;
        dialog("izin", ui, |ui| {
            let i = ink(ui);
            ui.set_width(342.0);
            ui.add(egui::Label::new(egui::RichText::new(&r.name).font(semi(18.0)).color(i.text)).truncate());
            ui.add_space(6.0);
            ui.add(egui::Label::new(egui::RichText::new(wants(r, f.input)).font(regular(14.0)).color(i.dim)).wrap());
            ui.add_space(16.0);
            if toggle(ui, "Selalu izinkan, tanpa bertanya lagi", self.always) { self.always = !self.always; }
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if button(ui, "Tolak", None, Kind::Quiet, vec2(167.0, 42.0), true).clicked() { answer = Some(Answer::No); }
                if button(ui, "Izinkan", None, Kind::Solid, vec2(167.0, 42.0), true).clicked() { answer = Some(if self.always { Answer::Always } else { Answer::Once }); }
            });
            ui.add_space(10.0);
            dim(ui, format!("Ditolak sendiri dalam {} detik.", r.until.saturating_duration_since(Instant::now()).as_secs()));
        });
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        // Klik yang sebenarnya untuk hal lain, sesaat sebelum kartunya muncul.
        if let Some(a) = answer.filter(|_| self.asked.1.elapsed() > Duration::from_millis(700)) { self.tell(|c| c.answer(r.no, a)); }
    }

    /// Tidak muncul di tengah sesi atau selagi mengisi sesuatu, kecuali diminta.
    fn update_dialog(&mut self, ui: &Ui, f: &Face) {
        let Some(u) = f.view.update.as_ref().filter(|u| !u.later) else { return };
        if u.step == Step::Done { return self.quit(ui.ctx()); }
        let waiting = matches!(u.step, Step::Offered | Step::Failed(_));
        let active = f.guest.is_some() || f.view.sessions > 0;
        if waiting && !u.asked && (active || self.ask.is_some() || self.edit.is_some()) { return; }
        let (mut later, mut go) = (false, false);
        let m = dialog("pembaruan", ui, |ui| {
            let i = ink(ui);
            ui.set_width(342.0);
            say(ui, format!("FalDesk {} tersedia", u.version), semi(18.0), i.text);
            ui.add_space(6.0);
            let (text, color) = match &u.step {
                Step::Getting(p) => (format!("Mengunduh, {p}%"), i.dim),
                Step::Installing | Step::Done if cfg!(windows) => ("Memasang. Jawab Ya bila Windows meminta izin.".into(), i.dim),
                Step::Installing | Step::Done => (if cfg!(target_os = "linux") { "Memasang. Isi kata sandi bila diminta." } else { "Memasang..." }.into(), i.dim),
                Step::Failed(m) => (m.clone(), i.bad),
                Step::Offered if active => (format!("Yang terpasang versi {}. Memperbarui akan memutus sesi yang sedang berjalan.", crate::update::VERSION), i.warn),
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
            ui.add_space(12.0);
            let quiet = f.view.prefs.quiet_updates;
            if toggle(ui, "Jangan tampilkan lagi", quiet) { self.tell(|c| c.set_quiet_updates(!quiet)); }
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                later |= button(ui, "Nanti", None, Kind::Quiet, vec2(167.0, 42.0), waiting).clicked();
                go |= button(ui, if matches!(u.step, Step::Failed(_)) { "Coba lagi" } else { "Perbarui" }, None, Kind::Solid, vec2(167.0, 42.0), waiting).clicked();
            });
        });
        if go { self.tell(Core::install_update); } else if waiting && (later || m) { self.tell(Core::postpone_update); }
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
        self.request_dialog(ui, f);
        self.drops(ui, f);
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
    /// Juga dipanggil selagi jendelanya tersembunyi.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        use egui::ViewportCommand::{CancelClose, Focus, Minimized, Visible};
        let show = || for c in [Visible(true), Minimized(false), Focus] { ctx.send_viewport_cmd(c); };
        let closing = ctx.input(|k| k.viewport().close_requested());
        #[cfg(not(windows))]
        if let Some(r) = self.core.as_ref().ok().and_then(|c| c.request()).filter(|r| r.no != self.asked.0) {
            // Orangnya mungkin sedang memakai aplikasi lain.
            (self.asked, self.always) = ((r.no, Instant::now()), false);
            show();
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
        }
        // FalDesk bisa berhari-hari hanya di baki, jadi jendelanya dimunculkan sendiri, sekali untuk tiap versi.
        if let Some(v) = self.core.as_ref().ok().and_then(|c| c.update_due()).filter(|v| self.announced.as_ref() != Some(v)) {
            self.announced = Some(v);
            // Tanpa `Focus`, supaya ketikan di aplikasi lain tidak terputus. Dijadikan teratas sebentar
            // menaikkannya ke depan; tanpa itu Windows menaruhnya di belakang yang sedang dipakai.
            let level = egui::ViewportCommand::WindowLevel;
            for c in [Visible(true), Minimized(false), level(egui::WindowLevel::AlwaysOnTop), level(egui::WindowLevel::Normal), egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational)] { ctx.send_viewport_cmd(c); }
        }
        #[cfg(windows)]
        let asked = { if self.wish.show.swap(false, Relaxed) { show(); } self.wish.quit.swap(false, Relaxed) };
        #[cfg(windows)]
        if self.wish.leave.swap(false, Relaxed) { return self.quit(ctx); }
        #[cfg(not(windows))]
        let asked = false;
        if self.quitting || !(closing || asked) { return; }
        let Ok(core) = self.core.clone() else { return };
        #[cfg(windows)]
        if let Some(d) = self.desk.get().filter(|_| !asked) {
            // PC ini tetap bisa dikendalikan; berhentinya lewat ikon baki.
            ctx.send_viewport_cmd(CancelClose);
            ctx.send_viewport_cmd(Visible(false));
            if !core.view().prefs.told_tray {
                d.say("FalDesk tetap berjalan", if core.accepting() { "PC ini masih bisa dikendalikan. Untuk membuka atau keluar, pakai ikon FalDesk di dekat jam." } else { "Untuk membuka atau keluar, pakai ikon FalDesk di dekat jam." });
                core.told_tray();
            }
            return;
        }
        // Di Mac pun komputernya tetap bisa dikendalikan; berhentinya lewat Cmd+Q.
        #[cfg(target_os = "macos")]
        if core.accepting() {
            for c in [CancelClose, Minimized(true)] { ctx.send_viewport_cmd(c); }
            return;
        }
        // Di Linux tidak ada ikon baki, jadi orangnya ditanya dulu.
        let hosting = cfg!(target_os = "linux") && core.accepting() && permit::screen();
        if core.guest().is_some() || core.view().sessions > 0 || hosting {
            if closing { ctx.send_viewport_cmd(CancelClose); }
            show();
            self.leaving = true;
        } else if asked { self.quit(ctx); }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        #[cfg(debug_assertions)]
        if let Some(mut s) = self.shots.take() { s.step(self, ui); self.shots = Some(s); return; }
        let f = match &self.core { Ok(c) => Face::of(c), Err(e) => Face::broken(e) };
        let active = f.guest.is_some() || f.view.sessions > 0 || cfg!(target_os = "linux") && f.open;
        self.leaving &= active;
        self.draw(ui, &f);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        #[cfg(windows)]
        if let Some(d) = self.desk.get() { d.stop(); }
        self.tell(Core::stop);
    }
}
