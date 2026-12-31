//! Windows service: menjalankan pembantu (`agent.rs`) sebagai SYSTEM di layar PC
//! ini, supaya layar kunci, layar login, dan UAC bisa dikendalikan.
//!
//! Service-nya sendiri tidak menyentuh jaringan atau layar. Ia hanya dipasang bila
//! pemilik PC menyalakannya, dan hanya menjalankan exe di Program Files, yang tidak
//! bisa diganti tanpa izin administrator.
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::DELETE;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, Owned, PCWSTR, PWSTR, w};

/// Build pengembangan memakai nama sendiri, supaya mencobanya tidak menyentuh yang terpasang.
const NAME: PCWSTR = if cfg!(debug_assertions) { w!("FalDeskUji") } else { w!("FalDesk") };
const KEY: PCWSTR = if cfg!(debug_assertions) { w!(r"Software\FalDeskUji") } else { w!(r"Software\FalDesk") };
/// Folder data pengguna yang menyalakannya; identitas dan daftar login dibaca dari sana.
const DATA: PCWSTR = w!("Data");
const NOBODY: u32 = u32::MAX;

pub fn name() -> String { unsafe { NAME.to_string() }.unwrap_or_default() }

/// Folder data yang dicatat saat dinyalakan; `None` bila service-nya tidak dipakai.
pub fn data_dir() -> Option<PathBuf> {
    let mut b = [0u16; 1024];
    let mut len = size_of_val(&b) as u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, KEY, DATA, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr().cast()), Some(&mut len)) };
    r.is_ok().then(|| PathBuf::from(String::from_utf16_lossy(&b[..(len as usize / 2).saturating_sub(1)]))).filter(|p| !p.as_os_str().is_empty())
}

// ------------------------------------------------------------ memasang

struct Handle(SC_HANDLE);
impl Drop for Handle { fn drop(&mut self) { unsafe { let _ = CloseServiceHandle(self.0); } } }

fn manager(access: u32) -> Result<Handle> { Ok(Handle(unsafe { OpenSCManagerW(None, None, access) }.context("membuka daftar service")?)) }

/// `None` bila belum terpasang.
fn open(access: u32) -> Result<Option<Handle>> {
    match unsafe { OpenServiceW(manager(SC_MANAGER_CONNECT)?.0, NAME, access) } {
        Ok(s) => Ok(Some(Handle(s))),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
        Err(e) => Err(e).context("membuka service FalDesk"),
    }
}

/// Dijalankan sebagai administrator. `exe` harus di Program Files.
pub fn turn_on(exe: &Path, data: &Path) -> Result<()> {
    ensure!(data.is_absolute() && data.join("host.key").is_file(), "folder data FalDesk tidak ditemukan");
    let v: Vec<u16> = data.to_str().context("letak folder data tidak dikenal")?.encode_utf16().chain([0]).collect();
    unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, KEY, DATA, REG_SZ.0, Some(v.as_ptr().cast()), size_of_val(&v[..]) as u32) }.ok().context("mencatat folder data")?;
    if open(SERVICE_QUERY_STATUS)?.is_none() {
        let run = HSTRING::from(format!("\"{}\" --service", exe.display()));
        let s = Handle(unsafe { CreateServiceW(manager(SC_MANAGER_CREATE_SERVICE)?.0, NAME, NAME, SERVICE_ALL_ACCESS, SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL, &run, None, None, None, None, None) }.context("memasang service")?);
        // Yang mogok dimulai lagi setelah lima detik.
        let mut again = SC_ACTION { Type: SC_ACTION_RESTART, Delay: 5000 };
        let plan = SERVICE_FAILURE_ACTIONSW { dwResetPeriod: 86400, cActions: 1, lpsaActions: &mut again, ..Default::default() };
        let about = SERVICE_DESCRIPTIONW { lpDescription: PWSTR(w!("Supaya PC ini bisa dikendalikan lewat FalDesk saat terkunci dan di layar login.").as_ptr().cast_mut()) };
        unsafe {
            let _ = ChangeServiceConfig2W(s.0, SERVICE_CONFIG_FAILURE_ACTIONS, Some((&raw const plan).cast()));
            let _ = ChangeServiceConfig2W(s.0, SERVICE_CONFIG_DESCRIPTION, Some((&raw const about).cast()));
        }
    }
    start()
}

/// Menghentikan dan menghapusnya. Tidak apa-apa bila tidak terpasang.
pub fn turn_off() -> Result<()> {
    stop()?;
    if let Some(s) = open(DELETE.0)? { unsafe { DeleteService(s.0) }.context("menghapus service")?; }
    let r = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, KEY) };
    if r != ERROR_FILE_NOT_FOUND { r.ok().context("menghapus catatan service")?; }
    Ok(())
}

pub fn start() -> Result<()> {
    let Some(s) = open(SERVICE_START)? else { bail!("service belum terpasang") };
    match unsafe { StartServiceW(s.0, None) } { Err(e) if e.code() != ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Err(e).context("menjalankan service"), _ => Ok(()) }
}

/// `true` bila tadinya terpasang, jadi perlu dijalankan lagi sesudahnya.
pub fn stop() -> Result<bool> {
    let Some(s) = open(SERVICE_STOP | SERVICE_QUERY_STATUS)? else { return Ok(false) };
    let mut now = SERVICE_STATUS::default();
    unsafe { let _ = ControlService(s.0, SERVICE_CONTROL_STOP, &mut now); }
    let t = Instant::now();
    loop {
        unsafe { QueryServiceStatus(s.0, &mut now) }?;
        if now.dwCurrentState == SERVICE_STOPPED { return Ok(true); }
        ensure!(t.elapsed() < Duration::from_secs(10), "service FalDesk tidak mau berhenti");
        std::thread::sleep(Duration::from_millis(100));
    }
}

// ------------------------------------------------------------ berjalan

/// Dipanggil Windows lewat `--service`.
pub fn run() -> Result<()> {
    let table = [SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(NAME.as_ptr().cast_mut()), lpServiceProc: Some(main) }, SERVICE_TABLE_ENTRYW::default()];
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.context("hanya bisa dijalankan oleh Windows")
}

struct Signals { stop: HANDLE, session: HANDLE }
// SAFETY: pegangan milik proses, dan tidak pernah ditutup.
unsafe impl Send for Signals {}
unsafe impl Sync for Signals {}
static SIGNALS: OnceLock<Signals> = OnceLock::new();

unsafe extern "system" fn control(code: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    let Some(s) = SIGNALS.get() else { return NO_ERROR.0 };
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => unsafe { let _ = SetEvent(s.stop); },
        SERVICE_CONTROL_SESSIONCHANGE => unsafe { let _ = SetEvent(s.session); },
        SERVICE_CONTROL_INTERROGATE => {}
        _ => return ERROR_CALL_NOT_IMPLEMENTED.0,
    }
    NO_ERROR.0
}

unsafe extern "system" fn main(_: u32, _: *mut PWSTR) {
    unsafe {
        let (Ok(stop), Ok(session)) = (CreateEventW(None, true, false, None), CreateEventW(None, false, false, None)) else { return };
        let s = SIGNALS.get_or_init(|| Signals { stop, session });
        let Ok(h) = RegisterServiceCtrlHandlerExW(NAME, Some(control), None) else { return };
        let tell = |state, takes| { let _ = SetServiceStatus(h, &SERVICE_STATUS { dwServiceType: SERVICE_WIN32_OWN_PROCESS, dwCurrentState: state, dwControlsAccepted: takes, ..Default::default() }); };
        tell(SERVICE_RUNNING, SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE);
        if let Err(e) = watch(s) { tracing::error!("service berhenti: {e:#}"); }
        tell(SERVICE_STOPPED, 0);
    }
}

/// Menjaga satu pembantu di layar yang sedang dipakai, sampai diminta berhenti.
fn watch(s: &Signals) -> Result<()> {
    // Pembantu tidak boleh tertinggal bila service ini mogok.
    let job = unsafe { Owned::new(CreateJobObjectW(None, None)?) };
    let limit = JOBOBJECT_EXTENDED_LIMIT_INFORMATION { BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION { LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, ..Default::default() }, ..Default::default() };
    unsafe { SetInformationJobObject(*job, JobObjectExtendedLimitInformation, (&raw const limit).cast(), size_of_val(&limit) as u32)?; }
    let mut agent: Option<(u32, Owned<HANDLE>)> = None;
    let mut pause = Duration::from_secs(1);
    loop {
        let now = unsafe { WTSGetActiveConsoleSessionId() };
        if let Some((_, p)) = agent.take_if(|a| a.0 != now) { unsafe { let _ = TerminateProcess(*p, 0); } }
        let began = Instant::now();
        if agent.is_none() && now != NOBODY {
            match launch(now, *job) {
                Ok(p) => { tracing::info!("pembantu berjalan di sesi {now}"); agent = Some((now, p)); }
                Err(e) => tracing::warn!("menjalankan pembantu: {e:#}"),
            }
        }
        let mut all = vec![s.stop, s.session];
        if let Some((_, p)) = &agent { all.push(**p); }
        let limit = if agent.is_some() || now == NOBODY { INFINITE } else { pause.as_millis() as u32 };
        let woken = unsafe { WaitForMultipleObjects(&all, false, limit) };
        if woken == WAIT_OBJECT_0 { return Ok(()); }
        if woken.0 == WAIT_OBJECT_0.0 + 2 || woken == WAIT_TIMEOUT {
            // Yang langsung mogok tidak dicoba terus-menerus.
            pause = if began.elapsed() > Duration::from_secs(60) { Duration::from_secs(1) } else { (pause * 2).min(Duration::from_secs(60)) };
            agent = None;
            if unsafe { WaitForSingleObject(s.stop, pause.as_millis() as u32) } == WAIT_OBJECT_0 { return Ok(()); }
        }
    }
}

/// Menjalankan pembantu di sesi `session`, dengan hak service ini.
fn launch(session: u32, job: HANDLE) -> Result<Owned<HANDLE>> {
    unsafe {
        let mut mine = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut mine)?;
        let mine = Owned::new(mine);
        let mut token = HANDLE::default();
        DuplicateTokenEx(*mine, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut token)?;
        let token = Owned::new(token);
        // Yang kedua membuat layar hitamnya bisa menutupi menu Start dan pemberitahuan.
        for (what, value) in [(TokenSessionId, session), (TokenUIAccess, 1)] { SetTokenInformation(*token, what, (&raw const value).cast(), 4).with_context(|| format!("menyiapkan hak {}", what.0))?; }
        let mut line: Vec<u16> = format!("\"{}\" --agent", std::env::current_exe()?.display()).encode_utf16().chain([0]).collect();
        let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(w!(r"winsta0\default").as_ptr().cast_mut()), ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        CreateProcessAsUserW(Some(*token), None, Some(PWSTR(line.as_mut_ptr())), None, None, false, CREATE_SUSPENDED | CREATE_NO_WINDOW, None, None, &si, &mut pi)?;
        let (process, thread) = (Owned::new(pi.hProcess), Owned::new(pi.hThread));
        if let Err(e) = AssignProcessToJobObject(job, *process) { let _ = TerminateProcess(*process, 1); return Err(e.into()); }
        ResumeThread(*thread);
        Ok(process)
    }
}
