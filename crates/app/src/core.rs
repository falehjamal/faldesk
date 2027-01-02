//! Otak aplikasi jendela: menjalankan host dan mencari PC lain di latar
//! belakang. Antarmuka hanya membaca [`Core::view`] dan memanggil perintah.
use crate::clip;
use crate::control::{Answer, Control, Guest, Request, Source};
use crate::files::Move;
use crate::session;
use crate::store::{self, Look, Prefs, Recent};
use crate::trust::{Known, Trust};
use crate::viewer::{Pass, Refused, Target};
use crate::update::{self, Offer};
use crate::wake;
use crate::words::{FORGOTTEN, TOO_OLD, explain};
use anyhow::{Context, Result, bail};
use rf_media::awake;
use rf_net::{EndpointId, Missing, Node, Options, Peer, ServerCode, knock, pair};
use rf_proto::id;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tokio::time::sleep;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Net {
    /// Tanpa kode server: hanya jaringan lokal.
    LanOnly,
    Connecting,
    Online,
    /// Ada kode server tapi tidak terjangkau; LAN tetap jalan.
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Join { Idle, Busy, Failed(String), /** Tidak bisa masuk tanpa PIN, dan sebabnya. */ NeedPin(String) }

/// Tujuan sambungan: dipilih dari daftar LAN, atau diketik.
#[derive(Debug, Clone)]
pub enum To { Peer(Peer), Typed(String) }

impl To {
    pub fn label(&self) -> String {
        match self { Self::Peer(p) => p.name.clone(), Self::Typed(t) => id::parse(t).filter(|_| knock::parse(t).is_none()).map_or_else(|| t.trim().to_string(), id::show) }
    }
}

/// Versi baru yang ditawarkan, dan sejauh mana pemasangannya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update { pub version: String, pub step: Step, /** Pengguna memilih nanti, atau tidak mau ditawari. */ pub later: bool, /** Pengguna sendiri yang membukanya, jadi tampil juga di tengah sesi. */ pub asked: bool }

/// Hasil tombol "Cek pembaruan"; yang ditemukan ada di [`View::update`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Check { #[default] Idle, Busy, Latest, Failed }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Offered,
    /// Persen yang sudah terunduh.
    Getting(u8),
    Installing,
    Failed(String),
    /// Versi baru sudah dibuka dan menunggu yang ini ditutup.
    Done,
}

/// Password permanen bisa ditebak kapan saja, tidak seperti PIN yang selalu berganti.
pub const MIN_PASSWORD: usize = 8;

#[derive(Clone)]
pub struct View {
    pub prefs: Prefs,
    pub server: Option<ServerCode>,
    pub id: Option<u32>,
    pub net: Net,
    pub lan: Vec<Peer>,
    pub join: Join,
    /// PC tujuan tidak menjawab dan sedang dibangunkan.
    pub waking: bool,
    /// Pesan sekali tampil, misalnya sesi diakhiri PC tujuan.
    pub note: Option<String>,
    /// Host tidak bisa jalan sama sekali.
    pub broken: Option<String>,
    /// Jendela sesi yang sedang terbuka.
    pub sessions: usize,
    pub update: Option<Update>,
    pub check: Check,
    /// Menyalakan atau mematikan pengendalian saat terkunci.
    pub helper: Helper,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Helper { #[default] Idle, /** Menunggu izin administrator. */ Busy, Failed(String) }

struct Inner {
    view: Mutex<View>,
    control: Arc<Control>,
    wake: Arc<dyn Fn() + Send + Sync>,
    viewer: Mutex<Option<Arc<Node>>>,
    joining: Mutex<Option<AbortHandle>>,
    endpoints: Mutex<Vec<rf_net::Endpoint>>,
    offer: Mutex<Option<Offer>>,
    shows: AtomicBool,
    /// Pemilih file untuk tamu sedang terbuka.
    picking: AtomicBool,
    /// Aplikasi sedang ditutup: jangan menyalakan host lagi.
    stopping: AtomicBool,
}

impl Inner {
    fn edit<T>(&self, f: impl FnOnce(&mut View) -> T) -> T {
        let r = f(&mut self.view.lock().unwrap());
        (self.wake)();
        r
    }

    /// Versi yang sama tidak ditawarkan dua kali, dan yang sedang dipasang tidak diganti.
    fn found(&self, o: Offer) {
        self.edit(|v| {
            if v.update.as_ref().is_some_and(|u| u.version == o.version || !matches!(u.step, Step::Offered | Step::Failed(_))) { return; }
            tracing::info!("versi {} tersedia", o.version);
            v.update = Some(Update { version: o.version.clone(), step: Step::Offered, later: v.prefs.quiet_updates, asked: false });
            *self.offer.lock().unwrap() = Some(o);
        });
    }

    /// PC yang sedang tidak menerima koneksi tidak perlu ditahan bangun.
    fn stay_ready(&self) { awake::stay_ready(self.view.lock().unwrap().prefs.ready && self.control.open()); }
}

pub struct Core { rt: tokio::runtime::Runtime, inner: Arc<Inner>, restart: mpsc::UnboundedSender<()> }

impl Core {
    /// `wake` dipanggil dari thread mana pun setiap kali ada yang berubah.
    pub fn start(source: Source, wake: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
        #[cfg(target_os = "linux")]
        crate::linux::remember_consent()?;
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let (prefs, server) = (Prefs::load(), store::server_code().unwrap_or_else(|e| { tracing::warn!("kode server tersimpan rusak, memakai bawaan: {e:#}"); store::built_in() }));
        let w = wake.clone();
        let control = Control::new(pair::random_pin()?, !prefs.view_only, Trust::open()?, move || w());
        control.set_password(store::password());
        let view = View { prefs, server, id: None, net: Net::LanOnly, lan: vec![], join: Join::Idle, waking: false, note: None, broken: None, sessions: 0, update: None, check: Check::Idle, helper: Helper::Idle };
        let inner = Arc::new(Inner { view: Mutex::new(view), control, wake, viewer: Mutex::new(None), joining: Mutex::new(None), endpoints: Mutex::default(), offer: Mutex::new(None), shows: AtomicBool::new(false), picking: AtomicBool::new(false), stopping: AtomicBool::new(false) });
        inner.stay_ready();
        if !inner.view.lock().unwrap().prefs.clip { clip::set_on(false); }
        let dark = inner.view.lock().unwrap().prefs.dark;
        inner.control.set_dark_allowed(dark);
        let (restart, restarts) = mpsc::unbounded_channel();
        rt.spawn(engine(inner.clone(), source, restarts));
        let i = inner.clone();
        rt.spawn(async move { update::watch(|o| i.found(o)).await });
        Ok(Self { rt, inner, restart })
    }

    pub fn view(&self) -> View { self.inner.view.lock().unwrap().clone() }
    pub fn pin(&self) -> String { self.inner.control.pin() }
    pub fn new_pin(&self) { if let Ok(p) = pair::random_pin() { self.inner.control.set_pin(p); } }
    pub fn has_password(&self) -> bool { self.inner.control.password().is_some() }

    /// Membuat, mengganti, atau dengan `None` menghapus password permanen. Berlaku seketika;
    /// yang sedang tersambung tidak terputus.
    pub fn set_password(&self, p: Option<&str>) -> Result<()> {
        let kept = match p.map(str::trim) {
            Some(p) if p.chars().count() < MIN_PASSWORD => bail!("Password minimal {MIN_PASSWORD} huruf atau angka."),
            Some(p) => Some(pair::stretch(p, store::identity("host")?.public().as_bytes())?),
            None => None,
        };
        store::save_password(kept.as_deref())?;
        self.inner.control.set_password(kept);
        (self.inner.wake)();
        Ok(())
    }

    pub fn accepting(&self) -> bool { self.inner.control.open() }
    pub fn set_accepting(&self, on: bool) { self.inner.control.set_open(on); self.inner.stay_ready(); }
    /// Tidak tidur sendiri selagi tercolok listrik, supaya selalu bisa dihubungi.
    pub fn set_ready(&self, on: bool) { self.save(|p| p.ready = on); self.inner.stay_ready(); }
    pub fn set_clip(&self, on: bool) { self.save(|p| p.clip = on); clip::set_on(on); }
    pub fn set_dark_allowed(&self, on: bool) { self.save(|p| p.dark = on); self.inner.control.set_dark_allowed(on); }
    /// Mengendalikan PC ini saat terkunci, di layar login, dan saat UAC bertanya.
    /// Windows meminta izin administrator dulu.
    #[cfg(windows)]
    pub fn set_helped(&self, on: bool) {
        let i = self.inner.clone();
        if std::mem::replace(&mut i.view.lock().unwrap().helper, Helper::Busy) == Helper::Busy { return; }
        self.rt.spawn(async move {
            let ask = move || -> Result<bool> {
                if !on { return crate::install::elevate("--help-off"); }
                let done = crate::install::elevate(&format!("--help-on \"{}\"", store::data_dir()?.display()))?;
                // Tanpa ini, setelah masuk ke Windows tidak ada yang menerima koneksi lagi.
                if done { crate::install::start_by_itself(true)?; }
                Ok(done)
            };
            let r = tokio::task::spawn_blocking(ask).await.unwrap_or_else(|e| Err(e.into()));
            if on && matches!(r, Ok(true)) { crate::agent::claim().await; }
            i.edit(|v| v.helper = match r {
                Ok(true) => Helper::Idle,
                Ok(false) => Helper::Failed("Izin tidak diberikan, jadi tidak ada yang berubah.".into()),
                Err(e) => { tracing::warn!("service: {e:#}"); Helper::Failed(format!("Gagal: {e:#}.")) }
            });
        });
    }

    pub fn input_allowed(&self) -> bool { self.inner.control.input() }
    pub fn guests(&self) -> Vec<Guest> { self.inner.control.guests() }
    /// File yang sedang atau terakhir berpindah ke dan dari tamu; kosong bila belum ada.
    pub fn moves(&self, g: &Guest) -> Vec<Move> { self.inner.control.files.moves(g.conn.remote_id()) }
    /// Tamu ini bisa ditawari file; versi lama tidak bisa.
    pub fn can_give(&self, g: &Guest) -> bool { self.inner.control.files.can_give(g.conn.remote_id()) }

    /// Tamu itu, selama ia masih tersambung. `no`: lihat [`Guest::no`].
    fn guest(&self, no: u64) -> Option<Guest> { self.guests().into_iter().find(|g| g.no() == no) }

    /// Menawarkan file atau folder ke satu tamu.
    pub fn give(&self, no: u64, chosen: Vec<PathBuf>) {
        let (Some(g), i) = (self.guest(no).filter(|g| self.can_give(g)), self.inner.clone()) else { return };
        self.rt.spawn_blocking(move || { i.control.files.give(g.conn.remote_id(), &chosen); (i.wake)(); });
    }

    /// Seperti `give`, dengan pemilih file.
    pub fn pick_to_give(&self, no: u64) {
        let (Some(g), i) = (self.guest(no), self.inner.clone()) else { return };
        if i.picking.swap(true, Relaxed) { return; }
        self.rt.spawn(async move {
            let chosen = rf_media::pick::choose(false, &format!("Kirim ke {}", g.name)).await;
            i.picking.store(false, Relaxed);
            if chosen.is_empty() { return; }
            let _ = tokio::task::spawn_blocking(move || { i.control.files.give(g.conn.remote_id(), &chosen); (i.wake)(); }).await;
        });
    }

    /// Membatalkan yang sedang ditawarkan atau dikirim dari sini.
    pub fn withdraw(&self, no: u64) { if let Some(g) = self.guest(no) { self.inner.control.files.withdraw(g.conn.remote_id()); } }
    pub fn kick(&self, no: u64) { self.inner.control.kick_one(no); }
    pub fn request(&self) -> Option<Request> { self.inner.control.request() }
    pub fn answer(&self, no: u64, a: Answer) { self.inner.control.answer(no, a); }

    /// Ada yang menampilkan permintaan izin, jadi host boleh menerimanya.
    pub fn can_show_requests(&self) { self.inner.shows.store(true, Relaxed); self.inner.control.set_askable(!self.view().prefs.pin_only); }

    pub fn set_pin_only(&self, on: bool) {
        self.save(|p| p.pin_only = on);
        self.inner.control.set_askable(!on && self.inner.shows.load(Relaxed));
    }

    /// PC lain yang loginnya tersimpan di sini.
    pub fn known(&self) -> Vec<Known> { self.inner.control.known() }
    pub fn knows(&self, g: &Guest) -> bool { self.inner.control.saved(g.conn.remote_id()) }
    pub fn forget_guest(&self, key: EndpointId) { self.inner.control.forget(key); }
    /// Kebalikannya: login PC ini di PC lain. Di sana tetap tercatat.
    pub fn forget_login(&self, key: EndpointId) { self.save(|p| p.forget_login(key)); }
    pub fn told_tray(&self) { self.save(|p| p.told_tray = true); }

    pub fn set_input_allowed(&self, on: bool) {
        self.inner.control.set_input(on);
        self.save(|p| p.view_only = !on);
    }

    pub fn set_look(&self, look: Look) { self.save(|p| p.look = look); }
    pub fn dismiss_note(&self) { self.inner.edit(|v| v.note = None); }

    pub fn postpone_update(&self) { self.inner.edit(|v| if let Some(u) = &mut v.update { (u.later, u.asked) = (true, false); }); }
    /// Membuka lagi dialog versi baru atas permintaan pengguna.
    pub fn show_update(&self) { self.inner.edit(|v| if let Some(u) = &mut v.update { (u.later, u.asked) = (false, true); }); }
    pub fn set_quiet_updates(&self, on: bool) { self.save(|p| p.quiet_updates = on); }

    /// Versi baru yang dialognya perlu dimunculkan sendiri, juga bila jendelanya sedang tersembunyi.
    pub fn update_due(&self) -> Option<String> {
        if !self.guests().is_empty() { return None; }
        let v = self.inner.view.lock().unwrap();
        v.update.as_ref().filter(|u| !u.later && u.step == Step::Offered && v.sessions == 0).map(|u| u.version.clone())
    }

    pub fn check_update(&self) {
        let i = self.inner.clone();
        if i.edit(|v| std::mem::replace(&mut v.check, Check::Busy)) == Check::Busy { return; }
        self.rt.spawn(async move {
            let now = match update::check().await {
                Ok(Some(o)) => { i.found(o); Check::Idle }
                Ok(None) => Check::Latest,
                Err(e) => { tracing::warn!("memeriksa versi baru: {e:#}"); Check::Failed }
            };
            i.edit(|v| v.check = now);
        });
    }

    /// Mengunduh dan memasang versi yang ditawarkan.
    pub fn install_update(&self) {
        let Some(o) = self.inner.offer.lock().unwrap().clone() else { return };
        let i = self.inner.clone();
        self.rt.spawn(async move {
            let step = |s: Step| i.edit(|v| if let Some(u) = &mut v.update { u.step = s; });
            step(Step::Getting(0));
            let o = update::newest(o).await;
            *i.offer.lock().unwrap() = Some(o.clone());
            i.edit(|v| if let Some(u) = &mut v.update { u.version = o.version.clone(); });
            let file = match update::download(&o, |p| step(Step::Getting(p))).await {
                Ok(f) => f,
                Err(e) => { tracing::warn!("mengunduh pembaruan: {e:#}"); return step(Step::Failed("Unduhan gagal. Periksa koneksi internet, lalu coba lagi.".into())); }
            };
            step(Step::Installing);
            step(match tokio::task::spawn_blocking(move || put_update(&file)).await {
                Ok(Ok(true)) => Step::Done,
                Ok(Ok(false)) => Step::Failed("Izin tidak diberikan, jadi FalDesk belum diperbarui.".into()),
                Ok(Err(e)) => { tracing::warn!("memasang pembaruan: {e:#}"); Step::Failed(format!("Pembaruan gagal: {e:#}.")) }
                Err(e) => Step::Failed(format!("Pembaruan gagal: {e}.")),
            });
        });
    }

    fn save(&self, f: impl FnOnce(&mut Prefs)) { self.inner.edit(|v| { f(&mut v.prefs); keep(v); }) }

    /// Memeriksa lalu menyimpan nama dan kode server. Kode kosong mematikan
    /// mode internet.
    pub fn apply(&self, name: &str, code: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() { bail!("Nama PC tidak boleh kosong."); }
        let server = match code.trim() { "" => store::built_in(), c => Some(c.parse::<ServerCode>().ok().context("Kode server tidak lengkap. Salin seluruhnya dari server.")?) };
        let changed = self.inner.edit(|v| {
            let changed = v.server != server || v.prefs.name != name;
            v.prefs.name = name.into();
            v.server = server.clone();
            keep(v);
            changed
        });
        if changed {
            store::save_server_code(server.as_ref())?;
            let _ = self.restart.send(());
        }
        Ok(())
    }

    pub fn connect(&self, to: To, pass: Pass) {
        self.cancel();
        self.inner.edit(|v| (v.join, v.waking, v.note) = (Join::Busy, false, None));
        let i = self.inner.clone();
        let task = self.rt.spawn(async move {
            if let Err(e) = join_awake(&i, to, pass).await {
                tracing::info!("sambungan berakhir: {e:#}");
                let need_pin = e.downcast_ref::<Refused>().is_some_and(|r| r.0 == FORGOTTEN || r.0 == TOO_OLD);
                i.edit(|v| if v.join == Join::Busy { v.join = if need_pin { Join::NeedPin(explain(&e)) } else { Join::Failed(explain(&e)) } } else if let Some(r) = e.downcast_ref::<Refused>() { v.note = Some(r.0.clone()) });
            }
        });
        *self.inner.joining.lock().unwrap() = Some(task.abort_handle());
    }

    /// Mengakhiri semua sesi dengan pamit, supaya pihak seberang langsung tahu
    /// dan tidak menunggu koneksi dinyatakan mati.
    pub fn stop(&self) {
        self.inner.stopping.store(true, Relaxed);
        self.inner.control.set_open(false);
        self.rt.block_on(farewell(&self.inner));
    }

    /// Membatalkan sambungan yang belum jadi; sesi yang sudah terbuka tidak ikut.
    pub fn cancel(&self) {
        if let Some(t) = self.inner.joining.lock().unwrap().take() { t.abort(); }
        self.inner.edit(|v| v.join = Join::Idle);
    }
}

#[cfg(windows)]
use crate::install::update as put_update;
#[cfg(target_os = "linux")]
use crate::linux::update as put_update;
#[cfg(target_os = "macos")]
use crate::mac::update as put_update;

fn keep(v: &View) { if let Err(e) = v.prefs.save() { tracing::warn!("menyimpan pengaturan: {e:#}"); } }

/// Seperti `join`, dan membangunkan PC tujuan yang tidak menjawab.
async fn join_awake(i: &Arc<Inner>, to: To, pass: Pass) -> Result<()> {
    let Err(e) = join(i, to.clone(), pass.clone()).await else { return Ok(()) };
    let prefs = i.view.lock().unwrap().prefs.clone();
    let macs = prefs.macs_of(&to.label(), match &to { To::Peer(p) => Some(p.addr.id), To::Typed(_) => None });
    let node = i.viewer.lock().unwrap().clone().filter(|_| wake::worth_it(&e) && !macs.is_empty());
    let Some(node) = node else { return Err(e) };
    i.edit(|v| v.waking = true);
    // Yang di daftar LAN bisa berganti alamat setelah bangun, jadi dicari lagi.
    let to = match to { To::Peer(p) => To::Typed(p.id.map_or_else(|| p.name.clone(), id::show)), t => t };
    wake::until_awake(node, &prefs, macs, || join(i, to.clone(), pass.clone())).await
}

async fn join(i: &Arc<Inner>, to: To, pass: Pass) -> Result<()> {
    let node = i.viewer.lock().unwrap().clone().context("jaringan belum siap")?;
    let (label, mut at) = (to.label(), None);
    let peer = match to {
        To::Peer(p) => p,
        // Alamat IP lebih dulu, karena 192.168.1.10 juga berisi sembilan angka.
        To::Typed(t) => match (knock::parse(&t), id::parse(&t)) {
            (Some(ip), _) => { at = Some(ip.to_string()); node.find_at(ip).await? }
            (_, Some(n)) => node.find(n).await?,
            _ => i.view.lock().unwrap().lan.iter().find(|p| p.name.eq_ignore_ascii_case(t.trim())).cloned().ok_or(Missing::NotHere)?,
        },
    };
    // Nama dari LAN lebih enak dibaca daripada ID yang diketik.
    let title = if peer.id.is_some_and(|n| id::show(n) == peer.name) { label } else { peer.name.clone() };
    let key = peer.addr.id;
    // PC lain yang memakai nama atau ID yang sama tidak boleh menerima ketikan.
    if matches!(pass, Pass::Saved) && !i.view.lock().unwrap().prefs.has_login(key) { return Err(Refused(FORGOTTEN.into()).into()); }
    let mut recent = Recent { label: title.clone(), target: at.or(peer.id.map(id::show)).unwrap_or_else(|| peer.name.clone()), key: None, macs: vec![] };
    let (keep_login, by_login) = (pass.keeps(), matches!(pass, Pass::Saved));
    let me = i.view.lock().unwrap().prefs.name.clone();
    let (o, open) = (i.clone(), Arc::new(OnceLock::new()));
    let (k, target) = (i.clone(), recent.target.clone());
    let _counted = Counted(i.clone(), open.clone());
    let r = session::run(&node, Target { addr: peer.addr, pass, me }, title, move |saved| {
        recent.key = (saved && keep_login).then_some(key);
        o.joining.lock().unwrap().take();
        let _ = open.set(());
        o.edit(|v| { v.sessions += 1; v.join = Join::Idle; v.prefs.remember(recent); keep(v); });
    }, move |macs| k.edit(|v| if v.prefs.keep_macs(&target, &macs) { keep(v); })).await;
    // Dihapus di PC tujuan: lain kali langsung minta PIN.
    if by_login && r.as_ref().is_err_and(|e| e.downcast_ref::<Refused>().is_some_and(|r| r.0 == FORGOTTEN)) { i.edit(|v| { v.prefs.forget_login(key); keep(v); }); }
    r
}

/// Mengurangi hitungan sesi saat selesai, apa pun sebabnya.
struct Counted(Arc<Inner>, Arc<OnceLock<()>>);
impl Drop for Counted { fn drop(&mut self) { if self.1.get().is_some() { self.0.edit(|v| v.sessions -= 1); } } }

async fn farewell(i: &Inner) {
    let all = std::mem::take(&mut *i.endpoints.lock().unwrap());
    let bye = async { for e in all { e.close().await; } };
    let _ = tokio::time::timeout(Duration::from_millis(1500), bye).await;
}

/// Menjalankan host dan pencarian LAN, dan memulainya lagi saat pengaturan
/// berubah atau ada kegagalan.
async fn engine(i: Arc<Inner>, source: Source, mut restarts: mpsc::UnboundedReceiver<()>) {
    loop {
        let failed = tokio::select! {
            r = serve(&i, source.clone()) => r.err(),
            r = restarts.recv() => { if r.is_none() { return; } None }
        };
        if i.stopping.load(Relaxed) { return; }
        i.viewer.lock().unwrap().take();
        farewell(&i).await;
        if let Some(e) = failed {
            i.edit(|v| (v.broken, v.lan) = (Some(format!("{e:#}")), vec![]));
            tokio::select! { _ = sleep(Duration::from_secs(5)) => {}, _ = restarts.recv() => {} }
        }
    }
}

async fn serve(i: &Arc<Inner>, source: Source) -> Result<()> {
    let (name, server) = { let v = i.view.lock().unwrap(); (v.prefs.name.clone(), v.server.clone()) };
    let node = |role: &'static str, host_name: Option<String>| { let server = server.clone(); async move { Node::start(Options { secret: store::identity(role)?, host_name, mdns: true, bind: None, server, web: None }).await } };
    let viewer = Arc::new(node("viewer", None).await?);
    i.endpoints.lock().unwrap().push(viewer.endpoint.clone());
    *i.viewer.lock().unwrap() = Some(viewer.clone());
    // Host yang memastikan server benar-benar terjangkau.
    let net = if server.is_none() { Net::LanOnly } else { Net::Connecting };
    i.edit(|v| (v.broken, v.lan, v.net) = (None, vec![], net));
    // Di layar login, pembantu yang menerima koneksi dengan identitas ini.
    #[cfg(windows)]
    if matches!(source, Source::Screen(_)) { crate::agent::claim().await; }
    let host = node("host", Some(name.clone())).await?;
    i.endpoints.lock().unwrap().push(host.endpoint.clone());
    let mut file = store::IdFile::open(server.as_ref())?;
    host.announce(&name, file.id)?;
    i.edit(|v| v.id = file.id);
    let me = host.endpoint.id();
    tokio::select! {
        r = crate::host::serve(&host, source, i.control.clone()) => r,
        _ = stay_online(&host, &name, &mut file, &i.control, |r| i.edit(|v| match r {
            Ok(id) => (v.id, v.net) = (Some(id), Net::Online),
            Err(_) => v.net = Net::Offline,
        })), if server.is_some() => Ok(()),
        _ = viewer.watch_lan(|mut l| { l.retain(|p| p.addr.id != me); i.edit(|v| v.lan = l); }) => Ok(()),
    }
}

/// Menjaga host tetap terdaftar di server. Tidak pernah selesai; tanpa internet
/// host tetap melayani LAN.
pub async fn stay_online(node: &Node, name: &str, file: &mut store::IdFile, control: &Control, on: impl Fn(Result<u32, String>)) {
    let mut wait = 1;
    loop {
        let began = std::time::Instant::now();
        let r = node.register(control.live(), |new| {
            if file.id != Some(new) {
                if let Err(e) = file.save(new).and_then(|_| node.announce(name, Some(new))) { tracing::warn!("menyimpan ID: {e:#}"); }
            }
            on(Ok(new));
        }).await;
        if let Err(e) = r { on(Err(format!("{e:#}"))); }
        if began.elapsed() > Duration::from_secs(20) { wait = 1; }
        sleep(Duration::from_secs(wait)).await;
        wait = (wait * 2).min(10);
    }
}
