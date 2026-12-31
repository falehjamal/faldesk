//! Pemasangan di Windows. Satu exe yang sama bisa dipakai langsung, memasang
//! dan memperbarui dirinya, lalu menghapus dirinya lewat Setelan Windows.
use crate::ui::TAGLINE;
pub use crate::update::VERSION;
use crate::service;
use crate::update::number;
use anyhow::{Context, Result, bail, ensure};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND};
use windows::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_DWORD, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{FOLDERID_CommonPrograms, FOLDERID_ProgramFiles, FOLDERID_PublicDesktop, IShellLinkW, KF_FLAG_DEFAULT, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, Interface, PCWSTR, w};

const SITE: &str = "https://faldesk.faleh.id";
const EXE: &str = "FalDesk.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Yang harus dilakukan saat exe ini dibuka tanpa perintah apa pun.
#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    Run,
    /// Sudah terpasang versi yang sama atau lebih baru: buka yang itu.
    HandOver,
    /// Tawarkan memasang, atau memperbarui versi yang disebut.
    Offer(Option<String>),
}

/// Letak semua yang dipasang. Di pengujian semuanya dialihkan ke tempat lain.
struct Place { dir: PathBuf, links: Vec<PathBuf>, hive: HKEY, key: String, firewall: bool }

pub fn start(portable: bool) -> Result<Start> {
    let place = Place::system()?;
    let me = std::env::current_exe()?;
    if portable || cfg!(debug_assertions) || me.parent() == Some(&place.dir) { return Ok(Start::Run); }
    Ok(decide(place.version().as_deref()))
}

fn decide(installed: Option<&str>) -> Start {
    match installed { Some(v) if number(v) >= number(VERSION) => Start::HandOver, v => Start::Offer(v.map(Into::into)) }
}

/// Membuka versi yang terpasang, dengan hak pengguna biasa.
pub fn open_installed() -> Result<()> {
    let exe = Place::system()?.exe();
    Command::new(&exe).spawn().with_context(|| format!("membuka {}", exe.display()))?;
    Ok(())
}

/// Menjalankan exe ini lagi dengan satu perintah.
pub fn again(arg: Option<&str>) -> Result<()> { Command::new(std::env::current_exe()?).args(arg).spawn()?; Ok(()) }

/// Dijalankan sebagai administrator, lihat [`elevate`].
pub fn put() -> Result<()> {
    // Service yang lama masih memakai exe lama sampai dijalankan ulang.
    let helped = service::stop()?;
    let r = Place::system()?.put(&std::env::current_exe()?);
    if helped { service::start()?; }
    r
}

pub fn remove() -> Result<()> {
    service::turn_off()?;
    let place = Place::system()?;
    for f in LOGS { let _ = std::fs::remove_file(place.dir.join(f)); }
    place.remove()
}

/// Catatan service dan pembantunya. Di samping exe, karena hanya sistem yang boleh menulis di sana.
const LOGS: [&str; 2] = ["service.txt", "agent.txt"];
pub fn log_of(arg: &str) -> Result<PathBuf> { Ok(std::env::current_exe()?.with_file_name(LOGS[(arg == "--agent") as usize])) }

/// Menyalakan pengendalian saat terkunci. Dijalankan sebagai administrator, lihat [`elevate`].
pub fn help_on(data: &str) -> Result<()> {
    ensure!(installed()?, "FalDesk harus dipasang dulu");
    service::turn_on(&std::env::current_exe()?, Path::new(data))
}

/// Yang berjalan ini exe yang terpasang, bukan yang dipakai tanpa dipasang.
pub fn installed() -> Result<bool> { Ok(cfg!(debug_assertions) || std::env::current_exe()? == Place::system()?.exe()) }

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

/// FalDesk dibuka sendiri, tanpa jendela, setiap kali pengguna ini masuk ke Windows.
pub fn starts_by_itself() -> bool { unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("FalDesk"), RRF_RT_REG_SZ, None, None, None) }.is_ok() }

pub fn start_by_itself(on: bool) -> Result<()> {
    if !on {
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("FalDesk")) };
        return if r == ERROR_FILE_NOT_FOUND { Ok(()) } else { r.ok().context("mengubah daftar mulai otomatis") };
    }
    let v: Vec<u16> = format!("\"{}\" --quiet", std::env::current_exe()?.display()).encode_utf16().chain([0]).collect();
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("FalDesk"), REG_SZ.0, Some(v.as_ptr().cast()), size_of_val(&v[..]) as u32) }.ok().context("mengubah daftar mulai otomatis")
}

/// Memasang `new` di atas versi yang sedang berjalan, lalu membukanya; ia
/// menunggu proses ini selesai. `false` bila pengguna menolak izinnya.
pub fn update(new: &Path) -> Result<bool> {
    let (place, me) = (Place::system()?, std::env::current_exe()?);
    let exe = if me.parent() == Some(&place.dir) {
        if !run_elevated(new, "--install")? { return Ok(false); }
        place.exe()
    } else {
        // Dipakai tanpa dipasang: berkasnya sendiri yang diganti.
        swap(&me, new)?;
        me
    };
    Command::new(&exe).arg("--updated").spawn().with_context(|| format!("membuka {}", exe.display()))?;
    Ok(true)
}

fn swap(exe: &Path, from: &Path) -> Result<()> {
    // Disalin lengkap dulu, supaya kegagalan tidak merusak versi lama.
    let new = exe.with_extension("baru");
    std::fs::copy(from, &new).with_context(|| format!("menyalin ke {}", new.display()))?;
    if exe.exists() { discard(exe)?; }
    std::fs::rename(&new, exe).with_context(|| format!("menulis {}", exe.display()))
}

/// Menjalankan exe ini sebagai administrator.
pub fn elevate(arg: &str) -> Result<bool> { run_elevated(&std::env::current_exe()?, arg) }

/// Menunggu sampai selesai. `false` bila pengguna menolak permintaan izinnya.
fn run_elevated(exe: &Path, arg: &str) -> Result<bool> {
    let (verb, exe, arg) = (HSTRING::from("runas"), HSTRING::from(exe), HSTRING::from(arg));
    let mut i = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_NOCLOSEPROCESS, nShow: SW_SHOWNORMAL.0,
        lpVerb: PCWSTR(verb.as_ptr()), lpFile: PCWSTR(exe.as_ptr()), lpParameters: PCWSTR(arg.as_ptr()), ..Default::default()
    };
    let mut code = 1;
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut i) { return if e.code() == ERROR_CANCELLED.to_hresult() { Ok(false) } else { Err(e.into()) }; }
        WaitForSingleObject(i.hProcess, INFINITE);
        let r = GetExitCodeProcess(i.hProcess, &mut code);
        let _ = CloseHandle(i.hProcess);
        r?;
    }
    // Rinciannya sudah ditampilkan proses itu sendiri.
    if code != 0 { bail!("tidak selesai"); }
    Ok(true)
}

impl Place {
    fn system() -> Result<Self> {
        Ok(Self {
            dir: folder(&FOLDERID_ProgramFiles)?.join("FalDesk"),
            links: vec![folder(&FOLDERID_CommonPrograms)?.join("FalDesk.lnk"), folder(&FOLDERID_PublicDesktop)?.join("FalDesk.lnk")],
            hive: HKEY_LOCAL_MACHINE,
            key: r"Software\Microsoft\Windows\CurrentVersion\Uninstall\FalDesk".into(),
            firewall: true,
        })
    }

    fn exe(&self) -> PathBuf { self.dir.join(EXE) }

    fn version(&self) -> Option<String> {
        let mut buf = [0u16; 64];
        let mut len = size_of_val(&buf) as u32;
        let r = unsafe { RegGetValueW(self.hive, &HSTRING::from(&self.key), &HSTRING::from("DisplayVersion"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) };
        if r.is_err() || !self.exe().is_file() { return None; }
        Some(String::from_utf16_lossy(&buf).trim_end_matches('\0').to_string())
    }

    fn put(&self, from: &Path) -> Result<()> {
        let exe = self.exe();
        std::fs::create_dir_all(&self.dir).with_context(|| format!("membuat {}", self.dir.display()))?;
        swap(&exe, from)?;
        for l in &self.links { shortcut(l, &exe).with_context(|| format!("membuat {}", l.display()))?; }
        if self.firewall { firewall(&exe, true)?; }

        let path = exe.display();
        for (name, value) in [
            ("DisplayName", "FalDesk".to_string()), ("DisplayVersion", VERSION.into()), ("Publisher", "FalDesk".into()), ("URLInfoAbout", SITE.into()),
            ("DisplayIcon", path.to_string()), ("InstallLocation", self.dir.display().to_string()),
            ("UninstallString", format!("\"{path}\" --uninstall")), ("QuietUninstallString", format!("\"{path}\" --remove")),
        ] {
            let v: Vec<u16> = OsStr::new(&value).encode_wide().chain([0]).collect();
            self.set(name, REG_SZ.0, v.as_ptr().cast(), size_of_val(&v[..]))?;
        }
        let size = (std::fs::metadata(&exe)?.len() / 1024) as u32;
        for (name, value) in [("NoModify", 1u32), ("NoRepair", 1), ("EstimatedSize", size)] { self.set(name, REG_DWORD.0, (&raw const value).cast(), 4)?; }
        Ok(())
    }

    fn set(&self, name: &str, kind: u32, data: *const std::ffi::c_void, len: usize) -> Result<()> {
        unsafe { RegSetKeyValueW(self.hive, &HSTRING::from(&self.key), &HSTRING::from(name), kind, Some(data), len as u32) }.ok().with_context(|| format!("mencatat {name}"))
    }

    /// Pengaturan dan ID di folder data pengguna sengaja tidak disentuh.
    fn remove(&self) -> Result<()> {
        let exe = self.exe();
        if self.firewall { firewall(&exe, false)?; }
        for l in &self.links { if l.exists() { std::fs::remove_file(l).with_context(|| format!("menghapus {}", l.display()))?; } }
        if exe.exists() { discard(&exe)?; }
        // Gagal hanya bila pengguna menaruh berkasnya sendiri di sana.
        let _ = std::fs::remove_dir(&self.dir);
        let r = unsafe { RegDeleteTreeW(self.hive, &HSTRING::from(&self.key)) };
        if r == ERROR_FILE_NOT_FOUND { return Ok(()); }
        r.ok().context("menghapus catatan pemasangan")
    }
}

/// Exe yang sedang berjalan tidak bisa dihapus, tapi bisa dipindah. Sisanya
/// dibersihkan Windows saat dinyalakan ulang.
fn discard(exe: &Path) -> Result<()> {
    if std::fs::remove_file(exe).is_ok() { return Ok(()); }
    let name = format!("FalDesk-{}.old", SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos());
    let mut old = std::env::temp_dir().join(&name);
    if std::fs::rename(exe, &old).is_err() {
        // Folder sementara bisa berada di drive lain.
        old = exe.with_file_name(&name);
        std::fs::rename(exe, &old).with_context(|| format!("mengganti {}", exe.display()))?;
    }
    let _ = unsafe { MoveFileExW(&HSTRING::from(old.as_path()), PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
    Ok(())
}

fn folder(id: &GUID) -> Result<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0.cast()));
        Ok(s?.into())
    }
}

fn shortcut(at: &Path, exe: &Path) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(exe))?;
        l.SetDescription(&HSTRING::from(TAGLINE))?;
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)?;
    }
    Ok(())
}

/// Tanpa aturan ini, Windows menanyakannya saat pertama dibuka, dan PC lain di
/// jaringan yang sama tidak bisa menyambung bila pertanyaannya ditutup.
fn firewall(exe: &Path, allow: bool) -> Result<()> {
    let program = format!("program=\"{}\"", exe.display());
    let netsh = |args: &str| Command::new(folder(&windows::Win32::UI::Shell::FOLDERID_System)?.join("netsh.exe")).raw_arg("advfirewall firewall").raw_arg(args).raw_arg(&program).creation_flags(CREATE_NO_WINDOW).output().context("menjalankan netsh");
    // Gagal bila belum ada aturan untuk exe ini, dan itu wajar.
    netsh("delete rule name=all")?;
    if !allow { return Ok(()); }
    let r = netsh("add rule name=FalDesk dir=in action=allow protocol=udp profile=any")?;
    if !r.status.success() { bail!("mengatur Windows Firewall: {}", String::from_utf8_lossy(&r.stdout).trim()); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_exe_offers_an_update_and_older_one_opens_what_is_installed() {
        assert_eq!(decide(None), Start::Offer(None));
        assert_eq!(decide(Some(VERSION)), Start::HandOver);
        assert_eq!(decide(Some("99.0.0")), Start::HandOver);
        assert_eq!(decide(Some("0.0.9")), Start::Offer(Some("0.0.9".into())));
    }

    /// Memasang, memperbarui saat versi lama masih berjalan, lalu menghapus.
    #[test]
    fn installs_updates_while_running_and_removes_everything() {
        let base = std::env::temp_dir().join(format!("faldesk-uji-{}", std::process::id()));
        let place = Place {
            dir: base.join("Program Files").join("FalDesk"), links: vec![base.join("menu.lnk"), base.join("desktop.lnk")],
            hive: HKEY_CURRENT_USER, key: format!(r"Software\FalDesk-uji-{}", std::process::id()), firewall: false,
        };
        std::fs::create_dir_all(&base).unwrap();
        // Program bawaan Windows yang berjalan beberapa detik tanpa jendela.
        let sample = folder(&windows::Win32::UI::Shell::FOLDERID_System).unwrap().join("ping.exe");
        assert_eq!(place.version(), None);
        place.put(&sample).unwrap();
        assert_eq!(place.version().as_deref(), Some(VERSION));
        assert!(place.links.iter().all(|l| l.is_file()));

        let mut old = Command::new(place.exe()).args(["-n", "20", "127.0.0.1"]).creation_flags(CREATE_NO_WINDOW).spawn().unwrap();
        place.put(&sample).unwrap();
        assert!(old.try_wait().unwrap().is_none(), "versi lama ikut mati");
        assert_eq!(std::fs::read(place.exe()).unwrap(), std::fs::read(&sample).unwrap());

        place.remove().unwrap();
        old.kill().unwrap();
        old.wait().unwrap();
        assert_eq!(place.version(), None);
        assert!(!place.dir.exists() && place.links.iter().all(|l| !l.exists()));
        place.remove().unwrap();
        std::fs::remove_dir_all(&base).unwrap();
        for f in std::fs::read_dir(std::env::temp_dir()).unwrap().flatten() {
            if f.file_name().to_string_lossy().starts_with("FalDesk-") { let _ = std::fs::remove_file(f.path()); }
        }
    }
}
