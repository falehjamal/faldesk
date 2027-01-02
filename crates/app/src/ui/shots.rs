//! Memotret tampilan dengan data contoh: `RF_SHOTS=folder FalDesk`, juga
//! dengan `--setup` untuk jendela pemasangan.
//! Hanya ada di build pengembangan.
use super::{App, Ask, Edit, Face, Visitor, Way, theme};
use crate::control::Request;
use crate::core::{Check, Join, Net, Step, To, Update, View};
use crate::files::Move;
use crate::store::{Look, Prefs, Recent};
use eframe::egui::{self, ScreenshotCallback, Ui, ViewportCommand};
use rf_net::{EndpointAddr, Peer, Route, SecretKey};
use std::path::PathBuf;
use crate::trust::Known;
use std::time::{Duration, Instant};

pub struct Shots { dir: PathBuf, at: usize, wait: u32 }

const NAMES: [&str; 26] = ["pengaturan-terbaru-terang", "pengaturan-versi-baru-gelap", "mac-layar-terang", "mac-layar-gelap", "mac-input-terang", "mac-minta-terang", "izin-terang", "login-gelap", "daftar-login-terang", "baru-terang", "mengunduh-gelap", "gagal-baru-terang", "nanti-terang", "tutup-terang", "awal-terang", "awal-gelap", "tamu-terang", "tamu-banyak-gelap", "pin-terang", "password-terang", "password-salah-gelap", "pin-salah-gelap", "menyambung-terang", "pengaturan-terang", "pengaturan-gelap", "kosong-terang"];

impl Shots {
    pub fn from_env() -> Option<Self> { std::env::var_os("RF_SHOTS").map(|d| Self { dir: d.into(), at: 0, wait: 0 }) }

    pub fn step(&mut self, app: &mut App, ui: &mut Ui) {
        let Some(name) = NAMES.get(self.at) else { ui.ctx().send_viewport_cmd(ViewportCommand::Close); return };
        let mut f = sample();
        if self.wait == 0 {
            (app.ask, app.edit, app.leaving) = (None, None, name.starts_with("tutup"));
            theme::set_look(ui.ctx(), if name.ends_with("gelap") { Look::Dark } else { Look::Light });
            app.typed = if name.starts_with("awal-gelap") { "316 989 830".into() } else { String::new() };
            if name.starts_with("pin") || name.starts_with("password") || name.starts_with("menyambung") {
                app.ask(To::Peer(f.view.lan[0].clone()), None, &f.view.prefs);
                if let Some(a) = &mut app.ask { a.focus = !name.contains("menyambung"); if name.starts_with("password") { (a.way, a.pin, a.focus) = (Way::Password, "rahasia-kantor".into(), false); } }
            }
            if name.starts_with("pengaturan") { app.edit = Some(Edit { name: "KANTOR-DEPAN".into(), code: String::new(), fresh: name.starts_with("pengaturan-terang"), password: String::new(), error: name.ends_with("gelap").then(|| "Kode server tidak lengkap. Salin seluruhnya dari server.".into()) }); }
        }
        if name.starts_with("menyambung") { f.view.join = Join::Busy; if let Some(a) = &mut app.ask { (a.sent, a.pin) = (true, "482917".into()); } }
        if name.starts_with("izin") || name.starts_with("login") {
            f.view.join = Join::Busy;
            let way = if name.starts_with("izin") { Way::Consent } else { Way::Login };
            app.ask = Some(Ask { to: To::Peer(f.view.lan[0].clone()), way, pin: String::new(), save: false, send: false, sent: true, wrong: None, focus: false });
        }
        f.view.prefs.ready = name.starts_with("pengaturan-gelap");
        // Login yang tersimpan, di daftar PC dan di Pengaturan.
        if name.starts_with("daftar-login") || name.starts_with("pengaturan") {
            f.view.prefs.recent[0].key = Some(f.view.lan[0].addr.id);
            let key = |n| SecretKey::from_bytes(&[n; 32]).public();
            f.known = vec![Known { name: "LAPTOP-RINA".into(), key: key(41) }, Known { name: "vivo V2207".into(), key: key(42) }];
        }
        if name.starts_with("daftar-login") { f.view.prefs.recent[0].key = Some(f.known[0].key); f.view.prefs.recent[1].key = Some(f.view.lan[0].addr.id); f.view.prefs.recent.swap(0, 1); }
        f.password = name.starts_with("pengaturan") && !name.starts_with("pengaturan-terbaru");
        if name.starts_with("password-salah") { if let Some(Ask { wrong, .. }) = &mut app.ask { *wrong = Some("Password salah. Huruf besar dan kecil dibedakan. FalDesk di PC tujuan juga harus versi 0.7.1 ke atas.".into()); } }
        if name.starts_with("pin-salah") { if let Some(Ask { wrong, .. }) = &mut app.ask { *wrong = Some("PIN salah. Lihat lagi PIN di PC tujuan.".into()); } }
        if name.starts_with("tamu") || name.starts_with("tutup") { f.guests = vec![Visitor { no: 1, name: "LAPTOP-RINA".into(), at: Instant::now() - Duration::from_secs(754), link: "P2P, 24 ms".into(), saved: true, takes: true, moves: vec![
            Move { title: "Menerima laporan-akhir-tahun.pdf".into(), detail: "43% dari 1,2 GB, 12,3 MB/dtk, sisa 3 menit".into(), part: Some(0.43), stop: false },
            Move { title: "Ditawarkan: foto-gudang.zip".into(), detail: "88,0 MB, menunggu diterima".into(), part: None, stop: true },
        ] }]; f.view.note = Some("Sesi diakhiri oleh PC tujuan.".into()); }
        if name.starts_with("tamu-banyak") { for (n, (name, link)) in [("vivo V2207", "LAN, 6 ms"), ("KASIR-PUSAT", "Relay, 41 ms")].into_iter().enumerate() { f.guests.push(Visitor { no: n as u64 + 2, name: name.into(), at: Instant::now() - Duration::from_secs(95), link: link.into(), saved: false, takes: n == 0, moves: vec![] }); } }
        if name.starts_with("kosong") { (f.view.id, f.view.net, f.view.lan, f.view.prefs.recent, f.open) = (None, Net::LanOnly, vec![], vec![], false); }
        let step = match *name { "baru-terang" | "nanti-terang" => Some(Step::Offered), "mengunduh-gelap" => Some(Step::Getting(62)), "gagal-baru-terang" => Some(Step::Failed("Unduhan gagal. Periksa koneksi internet, lalu coba lagi.".into())), _ => None };
        let step = step.or(name.starts_with("pengaturan-versi").then_some(Step::Offered));
        f.view.update = step.map(|step| Update { version: "0.3.0".into(), step, later: *name == "nanti-terang" || name.starts_with("pengaturan"), asked: false });
        if name.starts_with("pengaturan-terbaru") { f.view.check = Check::Latest; }
        f.blind = name.starts_with("mac-layar");
        f.mute = name.starts_with("mac-layar") || name.starts_with("mac-input");
        if name.starts_with("mac-minta") { f.request = Some(Request { no: 1, name: "LAPTOP-RINA".into(), route: Some(Route::Lan), until: Instant::now() + Duration::from_secs(48) }); }
        app.draw(ui, &f);
        self.snap(ui, name);
    }

    #[cfg(windows)]
    pub fn step_setup(&mut self, app: &mut super::setup::Setup, ui: &mut Ui) {
        use super::setup::Stage;
        let Some(name) = ["pasang-terang", "pasang-gelap", "perbarui-terang", "memasang-gelap", "gagal-terang"].get(self.at) else { ui.ctx().send_viewport_cmd(ViewportCommand::Close); return };
        theme::set_look(ui.ctx(), if name.ends_with("gelap") { Look::Dark } else { Look::Light });
        app.old = name.starts_with("perbarui").then(|| "0.0.9".into());
        app.stage = if name.starts_with("memasang") { Stage::Working } else if name.starts_with("gagal") { Stage::Failed("Izin tidak diberikan, jadi FalDesk belum dipasang.".into()) } else { Stage::Ask };
        app.draw(ui);
        self.snap(ui, name);
    }

    fn snap(&mut self, ui: &Ui, name: &str) {
        self.wait += 1;
        // Beberapa frame dulu, supaya animasi dan ukuran sudah mantap.
        if self.wait == 30 {
            let file = self.dir.join(format!("{name}.bmp"));
            ui.ctx().send_viewport_cmd(ViewportCommand::Screenshot(ScreenshotCallback::new(move |img| save(&file, &img))));
        }
        if self.wait == 34 { (self.at, self.wait) = (self.at + 1, 0); }
        ui.ctx().request_repaint();
    }
}

fn sample() -> Face {
    let peer = |name: &str, id| Peer { name: name.into(), id, addr: EndpointAddr::new(SecretKey::from_bytes(&[name.len() as u8; 32]).public()) };
    let recent = |label: &str, target: &str| Recent { label: label.into(), target: target.into(), key: None, macs: vec![] };
    let prefs = Prefs { name: "KANTOR-DEPAN".into(), portable: true, recent: vec![recent("SERVER-GUDANG", "702 118 453"), recent("PC-RUMAH", "559 030 217")], ..Default::default() };
    let view = View { prefs, server: None, id: Some(316_989_830), net: Net::Online, lan: vec![peer("KASIR-01", Some(418_227_906)), peer("LAPTOP-DESAIN", None)], join: Join::Idle, waking: false, note: None, broken: None, sessions: 0, update: None, check: Check::Idle, helper: Default::default() };
    Face { view, pin: "482917".into(), open: true, input: true, guests: vec![], known: vec![], password: false, blind: false, mute: false, request: None }
}

fn save(file: &std::path::Path, img: &egui::ColorImage) {
    let [w, h] = img.resolution();
    let mut b = Vec::with_capacity(54 + w * h * 4);
    b.extend(b"BM");
    for v in [(54 + w * h * 4) as u32, 0, 54, 40, w as u32, (h as i32).wrapping_neg() as u32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] { b.extend(v.to_le_bytes()); }
    for p in img.pixels() { b.extend([p.b(), p.g(), p.r(), 255]); }
    if let Err(e) = std::fs::write(file, b) { eprintln!("{}: {e}", file.display()); }
}
