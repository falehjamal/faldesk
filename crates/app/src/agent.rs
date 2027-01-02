//! Pembantu milik sistem, satu di layar PC ini, dijalankan `service.rs`. Tugasnya:
//!
//! - melihat layar yang tidak terbuka untuk aplikasi pengguna: layar kunci, layar
//!   login, dan UAC;
//! - menjalankan input, supaya layar itu dan jendela milik administrator bisa diklik;
//! - menerima koneksi selama belum ada yang masuk ke Windows, dan menyerahkannya
//!   begitu FalDesk milik pengguna berjalan.
//!
//! FalDesk pengguna menghubunginya lewat pipa bernama. Kedua ujungnya saling
//! memeriksa: pembantu hanya melayani exe FalDesk yang sama di layar yang sama, dan
//! FalDesk hanya percaya pada pipa milik sistem.
use crate::control::{Control, Source};
use crate::host::{self, Own};
use crate::store::{self, IdFile, Prefs};
use crate::trust::Trust;
use crate::{core, service};
use anyhow::{Context, Result, bail, ensure};
use rf_media::capture::Grab;
use rf_media::cover::Cover;
use rf_media::gpu::Gpu;
use rf_media::input::Injector;
use rf_media::share::{Handles, Reader, Writer};
use rf_media::{RECT, Texture, desktop};
use rf_net::{Node, Options};
use rf_proto::msg::{self, Input};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, split};
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT};
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT};
use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSEnumerateSessionsW, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName};
use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, PROCESS_DUP_HANDLE, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::{HSTRING, Owned, PWSTR, w};

/// Setelah ada yang masuk ke Windows, FalDesk miliknya ditunggu selama ini.
const SETTLE: Duration = Duration::from_secs(90);

type Area = [i32; 4];

#[derive(Debug, Serialize, Deserialize)]
enum ToAgent {
    /// FalDesk pengguna sudah berjalan dan akan menerima koneksi sendiri.
    Hello,
    /// Mulai atau berhenti melihat monitor ini.
    Watch(Option<u32>),
    /// Beserta letak monitornya.
    Input(Input, Area),
    /// Menghitamkan monitor atas nama seseorang, atau menampilkannya lagi.
    Dark(Option<String>),
}

#[derive(Debug, Serialize, Deserialize)]
enum FromAgent {
    /// Pembantu sudah melepas jaringan PC ini.
    Yours,
    Screen { handles: Handles, size: (u32, u32) },
    /// Orang di PC ini menguncinya selagi monitornya hitam.
    Locked,
}

async fn send<T: Serialize>(w: &mut (impl AsyncWrite + Unpin), m: &T) -> Result<()> { Ok(w.write_all(&msg::encode(m)?).await?) }

async fn receive<T: DeserializeOwned>(r: &mut (impl AsyncRead + Unpin)) -> Result<T> {
    let len = r.read_u32_le().await? as usize;
    ensure!(len <= msg::MAX_MSG, "pesan terlalu besar");
    let mut b = vec![0; len];
    r.read_exact(&mut b).await?;
    Ok(msg::decode(&b)?)
}

fn my_session() -> u32 { let mut s = 0; unsafe { let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut s); } s }
fn pipe_name() -> String { format!(r"\\.\pipe\{}-{}", service::name(), my_session()) }

// ------------------------------------------------------------ sisi pembantu

/// Hanya sistem yang boleh membuat pipa ini; pengguna yang sedang masuk boleh memakainya.
const RULES: windows::core::PCWSTR = w!("D:P(A;;GA;;;SY)(A;;0x12019b;;;IU)");
const USE: u32 = 0x12019b;

fn listen(name: &str, first: bool, system: bool) -> Result<NamedPipeServer> {
    let mut o = ServerOptions::new();
    o.first_pipe_instance(first).reject_remote_clients(true);
    if !system { return Ok(o.create(name)?); }
    let mut d = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(RULES, SDDL_REVISION_1, &mut d, None)?;
        let mut a = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: d.0, bInheritHandle: false.into() };
        let r = o.create_with_security_attributes_raw(name, (&raw mut a).cast());
        LocalFree(Some(HLOCAL(d.0)));
        Ok(r?)
    }
}

/// Proses di ujung sana, setelah dipastikan FalDesk yang sama di layar yang sama.
fn caller(p: &NamedPipeServer) -> Result<Owned<HANDLE>> {
    unsafe {
        let (mut id, mut session) = (0, 0);
        GetNamedPipeClientProcessId(HANDLE(p.as_raw_handle()), &mut id)?;
        ProcessIdToSessionId(id, &mut session)?;
        ensure!(session == my_session(), "dari layar lain");
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_DUP_HANDLE, false, id)?);
        let mut b = vec![0u16; 1024];
        let mut len = b.len() as u32;
        QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut len)?;
        let (exe, mine) = (String::from_utf16_lossy(&b[..len as usize]), std::env::current_exe()?);
        // Windows tidak membedakan huruf besar dan kecil.
        ensure!(cfg!(test) || exe.to_lowercase() == mine.to_string_lossy().to_lowercase(), "bukan FalDesk yang terpasang: {exe}");
        Ok(process)
    }
}

/// `sample`: layar tiruan, untuk pengujian.
pub struct Agent { taken: watch::Sender<usize>, hosting: watch::Sender<bool>, sample: bool }

impl Agent {
    pub fn new(sample: bool) -> Arc<Self> { Arc::new(Self { taken: watch::Sender::new(0), hosting: watch::Sender::new(false), sample }) }

    pub async fn serve(self: Arc<Self>, name: String) -> Result<()> {
        let mut first = true;
        loop {
            // Di pengujian pembuatnya bukan sistem, jadi aturan bawaan yang dipakai.
            let pipe = listen(&name, first, !cfg!(test)).context("membuka pipa")?;
            first = false;
            // Yang langsung pergi lagi tidak boleh menghentikan pembantu.
            if let Err(e) = pipe.connect().await { tracing::debug!("pipa: {e}"); continue; }
            let process = match caller(&pipe) { Ok(p) => p, Err(e) => { tracing::warn!("ditolak: {e:#}"); continue } };
            // SAFETY: pegangan proses boleh dipakai dari thread mana pun.
            let (me, process) = (self.clone(), Arc::new(Peer(process)));
            tokio::spawn(async move { let r = me.client(pipe, process).await; tracing::debug!("FalDesk pergi: {:?}", r.err()); });
        }
    }

    async fn client(&self, pipe: NamedPipeServer, process: Arc<Peer>) -> Result<()> {
        let (mut rx, mut tx) = split(pipe);
        let (out, mut outs) = unbounded_channel::<FromAgent>();
        let _writer = rf_net::AbortOnDrop(tokio::spawn(async move { while let Some(m) = outs.recv().await { if send(&mut tx, &m).await.is_err() { break; } } }));
        let (mut eyes, mut hands, mut _cover, mut _here) = (None::<Eyes>, None, None, None);
        loop {
            match receive::<ToAgent>(&mut rx).await? {
                ToAgent::Hello => {
                    _here = Some(Here::new(&self.taken));
                    let _ = self.hosting.subscribe().wait_for(|h| !h).await;
                    let _ = out.send(FromAgent::Yours);
                }
                ToAgent::Watch(m) => { drop(eyes.take()); eyes = m.map(|m| Eyes::open(if self.sample { Source::Synthetic(Duration::ZERO) } else { Source::Screen(m as usize) }, out.clone(), process.clone())); }
                ToAgent::Input(i, area) => { let _ = hands.get_or_insert_with(open_hands).send((i, area)); }
                ToAgent::Dark(who) => {
                    _cover = None;
                    let o = out.clone();
                    if let Some(who) = who.filter(|_| !self.sample) { _cover = Cover::new(&who, move || { let _ = o.send(FromAgent::Locked); }).inspect_err(|e| tracing::warn!("layar hitam: {e:#}")).ok(); }
                }
            }
        }
    }
}

struct Peer(Owned<HANDLE>);
// SAFETY: pegangan proses boleh dipakai dari thread mana pun.
unsafe impl Send for Peer {}
unsafe impl Sync for Peer {}

/// Satu FalDesk pengguna yang sedang tersambung.
struct Here(watch::Sender<usize>);
impl Here { fn new(n: &watch::Sender<usize>) -> Self { n.send_modify(|n| *n += 1); Self(n.clone()) } }
impl Drop for Here { fn drop(&mut self) { self.0.send_modify(|n| *n -= 1); } }

/// Saat salurannya ditutup, `Injector` dilepas beserta tombol yang masih ditahan.
fn open_hands() -> mpsc::Sender<(Input, Area)> {
    let (tx, inputs) = mpsc::channel::<(Input, Area)>();
    let work = move || {
        let mut inj = Injector::new(RECT::default());
        for (i, [left, top, right, bottom]) in inputs { desktop::follow(); inj.set_screen(RECT { left, top, right, bottom }); inj.apply(i); }
        desktop::follow();
    };
    if let Err(e) = thread::Builder::new().name("tangan".into()).spawn(work) { tracing::error!("tangan: {e}"); }
    tx
}

/// Selama nilai ini hidup, satu monitor dilihat.
struct Eyes { stop: Arc<AtomicBool> }
impl Drop for Eyes { fn drop(&mut self) { self.stop.store(true, Relaxed); } }

impl Eyes {
    fn open(source: Source, out: UnboundedSender<FromAgent>, process: Arc<Peer>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let work = move || while !s.load(Relaxed) {
            if let Err(e) = look(&source, &s, &out, &process) { tracing::warn!("melihat layar: {e:#}"); thread::sleep(Duration::from_millis(300)); }
        };
        if let Err(e) = thread::Builder::new().name("mata".into()).spawn(work) { tracing::error!("mata: {e}"); }
        Self { stop }
    }
}

fn look(source: &Source, stop: &AtomicBool, out: &UnboundedSender<FromAgent>, process: &Peer) -> Result<()> {
    rf_media::init_thread()?;
    desktop::follow();
    let (gpu, mut own) = Own::new(source)?;
    let mut shared: Option<Writer> = None;
    while !stop.load(Relaxed) {
        if own.blocked() { desktop::follow(); }
        if own.grab(&gpu, Duration::from_millis(50))? == Grab::Same { continue; }
        if shared.as_ref().is_none_or(|w| w.size != own.size()) {
            let w = Writer::new(&gpu, own.size())?;
            if out.send(FromAgent::Screen { handles: w.hand(*process.0)?, size: w.size }).is_err() { return Ok(()); }
            shared = Some(w);
        }
        if let Some(w) = &shared { w.put(&gpu, own.texture())?; }
    }
    Ok(())
}

/// `--agent`: dijalankan service sebagai SYSTEM di layar PC ini.
pub fn run() -> Result<()> {
    rf_media::init_process();
    // Folder ini milik pengguna: hanya dibaca, supaya hak sistem tidak bisa dipakai untuk menulis ke tempat lain.
    let data = service::data_dir().context("service belum dinyalakan")?;
    store::READ_ONLY.store(true, Relaxed);
    let _ = store::DATA_DIR.set(data);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let me = Agent::new(false);
    rt.block_on(async {
        let mut serving = tokio::spawn(me.clone().serve(pipe_name()));
        tokio::select! { r = &mut serving => r?, r = host_until_someone_comes(&me) => { r?; serving.await? } }
    })
}

/// Belum ada yang masuk ke Windows, juga lewat Remote Desktop atau sebagai pengguna
/// lain. Yang sudah masuk mungkin sedang menjalankan FalDesk dengan identitas yang sama.
fn nobody_in() -> bool {
    let (mut all, mut n) = (std::ptr::null_mut(), 0);
    if unsafe { WTSEnumerateSessionsW(None, 0, 1, &mut all, &mut n) }.is_err() { return false; }
    let ids: Vec<u32> = unsafe { std::slice::from_raw_parts(all, n as usize) }.iter().map(|s| s.SessionId).collect();
    unsafe { WTSFreeMemory(all.cast()) };
    ids.into_iter().all(|id| {
        let (mut p, mut n) = (PWSTR::null(), 0);
        unsafe {
            if WTSQuerySessionInformationW(None, id, WTSUserName, &mut p, &mut n).is_err() { return true; }
            let empty = p.is_null() || *p.0 == 0;
            WTSFreeMemory(p.0.cast());
            empty
        }
    })
}

/// Menerima koneksi di layar login. Selesai untuk seterusnya setelah ada yang
/// masuk: keluar dari Windows membuka layar baru, dengan pembantu baru.
async fn host_until_someone_comes(me: &Agent) -> Result<()> {
    let link = tokio::spawn(stay_linked(false, None));
    while nobody_in() && *me.taken.borrow() == 0 {
        // Tanpa login yang tersimpan dan password permanen, tidak ada yang bisa masuk.
        if !Trust::open()?.list().is_empty() || store::password().is_some() { if let Err(e) = host(me).await { tracing::warn!("menerima koneksi: {e:#}"); } }
        sleep(Duration::from_secs(5)).await;
    }
    link.abort();
    Ok(())
}

async fn host(me: &Agent) -> Result<()> {
    let (prefs, server) = (Prefs::load(), store::server_code()?);
    let mut file = IdFile::open(server.as_ref())?;
    // PIN kosong: hanya login yang tersimpan dan password permanen yang berlaku.
    let control = Control::new(String::new(), !prefs.view_only, Trust::open()?, || {});
    control.set_password(store::password());
    let node = Node::start(Options { secret: store::identity("host")?, host_name: Some(prefs.name.clone()), mdns: true, bind: None, server: server.clone(), web: None }).await?;
    me.hosting.send_replace(true);
    tracing::info!("menerima koneksi di layar login");
    node.announce(&prefs.name, file.id)?;
    let (mut taken, settled) = (me.taken.subscribe(), async {
        while nobody_in() { sleep(Duration::from_secs(3)).await; }
        sleep(SETTLE).await;
    });
    let r = tokio::select! {
        r = host::serve(&node, Source::Screen(0), control.clone()) => r,
        _ = core::stay_online(&node, &prefs.name, &mut file, &control, |_| {}), if server.is_some() => Ok(()),
        _ = taken.wait_for(|n| *n > 0) => Ok(()),
        _ = settled => Ok(()),
    };
    // Pamit dulu, supaya yang tersambung langsung pindah ke FalDesk pengguna.
    let _ = timeout(Duration::from_millis(1500), node.endpoint.close()).await;
    drop(node);
    me.hosting.send_replace(false);
    r
}

// ------------------------------------------------------------ sisi FalDesk pengguna

type Seen = (Handles, (u32, u32));

pub struct Link { tx: UnboundedSender<ToAgent>, seen: Mutex<Option<Seen>>, locked: Mutex<Option<Box<dyn Fn() + Send>>> }

static LINK: Mutex<Option<Arc<Link>>> = Mutex::new(None);

fn link() -> Option<Arc<Link>> { LINK.lock().unwrap().clone().filter(|l| !l.tx.is_closed()) }

pub fn here() -> bool { link().is_some() }

/// Menjalankan input lewat pembantu. `area`: letak monitor yang sedang dikirim.
pub fn click(i: Input, r: RECT) { if let Some(l) = link() { let _ = l.tx.send(ToAgent::Input(i, [r.left, r.top, r.right, r.bottom])); } }

/// Menghubungi pembantu bila service-nya dipakai, lalu menunggu sampai ia
/// melepas jaringan PC ini.
pub async fn claim() {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if service::data_dir().is_none() || RUNNING.swap(true, Relaxed) { return; }
    let (ready, mut told) = watch::channel(false);
    tokio::spawn(async move { stay_linked(true, Some(ready)).await; RUNNING.store(false, Relaxed); });
    let _ = timeout(Duration::from_secs(5), told.wait_for(|t| *t)).await;
}

/// `hello`: mengambil alih tugas menerima koneksi. Selesai bila service-nya dimatikan.
async fn stay_linked(hello: bool, ready: Option<watch::Sender<bool>>) {
    while service::data_dir().is_some() {
        // Sesaat setelah melayani yang lain, pembantu belum membuka pipa berikutnya.
        let mut pipe = connect(&pipe_name());
        for _ in 0..10 { if pipe.is_ok() { break; } sleep(Duration::from_millis(100)).await; pipe = connect(&pipe_name()); }
        match pipe { Ok(p) => { let r = talk(p, hello, ready.as_ref()).await; tracing::info!("pembantu pergi: {:?}", r.err()); } Err(e) => tracing::debug!("pembantu belum ada: {e:#}") }
        // Yang tidak ada tidak perlu ditunggu.
        if let Some(r) = &ready { r.send_replace(true); }
        sleep(Duration::from_secs(3)).await;
    }
}

fn connect(name: &str) -> Result<NamedPipeClient> {
    unsafe {
        let h = CreateFileW(&HSTRING::from(name), USE, FILE_SHARE_NONE, None, OPEN_EXISTING, FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, None)?;
        let p = NamedPipeClient::from_raw_handle(h.0)?;
        // Program lain bisa lebih dulu membuat pipa bernama sama, tapi tidak bisa membuatnya milik sistem.
        let (mut owner, mut d) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
        GetSecurityInfo(h, SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, Some(&mut owner), None, None, None, Some(&mut d)).ok()?;
        let system = IsWellKnownSid(owner, WinLocalSystemSid).as_bool() || IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool();
        LocalFree(Some(HLOCAL(d.0)));
        if !(system || cfg!(test)) { bail!("pipa ini bukan milik sistem"); }
        Ok(p)
    }
}

async fn talk(pipe: NamedPipeClient, hello: bool, ready: Option<&watch::Sender<bool>>) -> Result<()> {
    let (mut rx, mut tx) = split(pipe);
    let (to, mut all) = unbounded_channel();
    let l = Arc::new(Link { tx: to, seen: Mutex::new(None), locked: Mutex::new(None) });
    let _writer = rf_net::AbortOnDrop(tokio::spawn(async move { while let Some(m) = all.recv().await { if send(&mut tx, &m).await.is_err() { break; } } }));
    if hello { let _ = l.tx.send(ToAgent::Hello); }
    *LINK.lock().unwrap() = Some(l.clone());
    let r = async {
        loop {
            match receive::<FromAgent>(&mut rx).await? {
                FromAgent::Yours => if let Some(r) = ready { r.send_replace(true); },
                FromAgent::Screen { handles, size } => *l.seen.lock().unwrap() = Some((handles, size)),
                // Diambil dulu: yang dipanggil melepas layar hitamnya, dan itu mengunci tempat yang sama.
                FromAgent::Locked => { let f = l.locked.lock().unwrap().take(); if let Some(f) = f { f(); } }
            }
        }
    }.await;
    LINK.lock().unwrap().take_if(|n| Arc::ptr_eq(n, &l));
    r
}

/// Layar yang dilihat lewat pembantu.
pub struct Far { link: Arc<Link>, reader: Option<Reader>, since: Instant }

impl Drop for Far { fn drop(&mut self) { let _ = self.link.tx.send(ToAgent::Watch(None)); } }

impl Far {
    /// `None` bila pembantunya tidak ada.
    pub fn open(monitor: usize) -> Option<Self> {
        let link = link()?;
        link.seen.lock().unwrap().take();
        link.tx.send(ToAgent::Watch(Some(monitor as u32))).ok()?;
        Some(Self { link, reader: None, since: Instant::now() })
    }

    pub fn gone(&self) -> bool { self.link.tx.is_closed() || self.reader.is_none() && self.since.elapsed() > Duration::from_secs(3) }
    /// Kosong sampai gambar pertamanya datang.
    pub fn picture(&self) -> Option<(&Texture, (u32, u32))> { self.reader.as_ref().map(|r| (r.texture(), r.size)) }

    pub fn grab(&mut self, gpu: &Gpu, t: Duration) -> Result<Grab> {
        if let Some((handles, size)) = self.link.seen.lock().unwrap().take() { self.reader = Some(Reader::open(gpu, handles, size)?); }
        match &self.reader { Some(r) => r.grab(gpu, t), None => { thread::sleep(t.max(Duration::from_millis(5))); Ok(Grab::Same) } }
    }
}

/// Layar hitam lewat pembantu, yang bisa menutupi menu Start dan pemberitahuan juga.
pub struct FarCover(Arc<Link>);
impl Drop for FarCover { fn drop(&mut self) { self.0.locked.lock().unwrap().take(); let _ = self.0.tx.send(ToAgent::Dark(None)); } }

impl FarCover {
    pub fn new(who: &str, locked: impl Fn() + Send + 'static) -> Option<Self> {
        let l = link()?;
        *l.locked.lock().unwrap() = Some(Box::new(locked));
        l.tx.send(ToAgent::Dark(Some(who.into()))).ok()?;
        Some(Self(l))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Pembantu tiruan di proses ini, dengan layar tiruan. Hanya satu yang boleh hidup.
    pub struct Fake { pub agent: Arc<Agent>, _tasks: [rf_net::AbortOnDrop; 2] }
    impl Fake {
        pub async fn start() -> Self {
            let (agent, name) = (Agent::new(true), format!(r"\\.\pipe\FalDesk-uji-{}", rf_net::SecretKey::generate().public().fmt_short()));
            let serving = tokio::spawn({ let (a, n) = (agent.clone(), name.clone()); async move { a.serve(n).await.unwrap(); } });
            let (ready, mut told) = watch::channel(false);
            let talking = tokio::spawn(async move {
                let pipe = loop { match connect(&name) { Ok(p) => break p, Err(_) => sleep(Duration::from_millis(10)).await } };
                let _ = talk(pipe, true, Some(&ready)).await;
            });
            timeout(Duration::from_secs(5), told.wait_for(|t| *t)).await.expect("pembantu tidak menjawab").unwrap();
            Self { agent, _tasks: [rf_net::AbortOnDrop(serving), rf_net::AbortOnDrop(talking)] }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_agent_lets_go_of_the_network_before_answering() {
        let agent = Agent::new(true);
        agent.hosting.send_replace(true);
        let name = format!(r"\\.\pipe\FalDesk-serah-{}", rf_net::SecretKey::generate().public().fmt_short());
        let _serving = rf_net::AbortOnDrop(tokio::spawn({ let (a, n) = (agent.clone(), name.clone()); async move { a.serve(n).await.unwrap(); } }));
        let mut pipe = loop { match connect(&name) { Ok(p) => break p, Err(_) => sleep(Duration::from_millis(10)).await } };
        send(&mut pipe, &ToAgent::Hello).await.unwrap();
        agent.taken.subscribe().wait_for(|n| *n == 1).await.unwrap();
        assert!(timeout(Duration::from_millis(300), pipe.read_u8()).await.is_err(), "menjawab selagi masih menerima koneksi");
        agent.hosting.send_replace(false);
        assert!(matches!(timeout(Duration::from_secs(5), receive::<FromAgent>(&mut pipe)).await.unwrap().unwrap(), FromAgent::Yours));
        drop(pipe);
        timeout(Duration::from_secs(5), agent.taken.subscribe().wait_for(|n| *n == 0)).await.expect("kepergiannya tidak diketahui").unwrap();
    }

    /// Aturan pipanya: pengguna yang sedang masuk boleh memakainya, tapi tidak bisa membuat kembarannya.
    #[tokio::test]
    async fn the_pipe_can_be_used_but_not_copied() {
        let name = format!(r"\\.\pipe\FalDesk-aturan-{}", rf_net::SecretKey::generate().public().fmt_short());
        let mut pipe = listen(&name, true, true).unwrap();
        let mut there = connect(&name).unwrap();
        pipe.connect().await.unwrap();
        assert!(caller(&pipe).is_ok());
        send(&mut there, &ToAgent::Watch(None)).await.unwrap();
        assert!(matches!(receive::<ToAgent>(&mut pipe).await.unwrap(), ToAgent::Watch(None)));
        send(&mut pipe, &FromAgent::Yours).await.unwrap();
        assert!(matches!(receive::<FromAgent>(&mut there).await.unwrap(), FromAgent::Yours));
        assert!(listen(&name, false, false).is_err(), "program lain bisa menyamar sebagai pembantu");
    }

    #[test]
    #[ignore = "butuh orang yang sedang masuk ke Windows"]
    fn someone_is_signed_in_while_tests_run() { assert!(!nobody_in(), "pembantu akan memakai identitas yang sama dengan FalDesk pengguna"); }
}
