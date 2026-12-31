//! Yang diingat antar pemakaian, di `%LOCALAPPDATA%\FalDesk`, atau
//! `~/Library/Application Support/FalDesk` di macOS.
use anyhow::{Context, Result};
use rf_net::{EndpointId, SecretKey, ServerCode};
use rf_proto::id;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::OnceLock;

/// Diisi aplikasi Android, yang baru tahu foldernya saat berjalan.
pub static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
#[cfg(target_os = "android")]
pub static DOWNLOADS: OnceLock<PathBuf> = OnceLock::new();

pub fn data_dir() -> Result<PathBuf> {
    let dir = match DATA_DIR.get().map(|d| d.clone().into_os_string()).or_else(|| std::env::var_os("FALDESK_DATA")) {
        Some(d) => PathBuf::from(d),
        None if cfg!(target_os = "macos") => PathBuf::from(std::env::var_os("HOME").context("HOME tidak ada")?).join("Library/Application Support/FalDesk"),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA tidak ada")?).join("FalDesk"),
    };
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Folder Unduhan pengguna, juga bila sudah dipindah ke drive lain.
/// `FALDESK_DOWNLOADS` menggantinya, misalnya untuk mencoba.
#[cfg(windows)]
pub fn downloads() -> Result<PathBuf> {
    if let Some(d) = std::env::var_os("FALDESK_DOWNLOADS") { return Ok(d.into()); }
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::{FOLDERID_Downloads, KF_FLAG_CREATE, SHGetKnownFolderPath}};
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_CREATE, None).context("folder Unduhan tidak ditemukan")?;
        let dir = PathBuf::from(p.to_hstring().to_os_string());
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(dir)
    }
}

#[cfg(target_os = "macos")]
pub fn downloads() -> Result<PathBuf> {
    if let Some(d) = std::env::var_os("FALDESK_DOWNLOADS") { return Ok(d.into()); }
    Ok(PathBuf::from(std::env::var_os("HOME").context("HOME tidak ada")?).join("Downloads"))
}

#[cfg(target_os = "android")]
pub fn downloads() -> Result<PathBuf> { DOWNLOADS.get().cloned().context("folder Download tidak diketahui") }

/// Kunci identitas tetap per PC. Host dan viewer dipisah supaya satu PC bisa
/// menjalankan keduanya sekaligus.
pub fn identity(role: &str) -> Result<SecretKey> {
    let file = data_dir()?.join(format!("{role}.key"));
    if let Ok(b) = std::fs::read(&file) {
        let b: [u8; 32] = b.try_into().ok().with_context(|| format!("{} rusak; hapus untuk membuat identitas baru", file.display()))?;
        return Ok(SecretKey::from_bytes(&b));
    }
    let key = SecretKey::generate();
    std::fs::write(&file, key.to_bytes())?;
    Ok(key)
}

/// Yang ditanam saat build (`FALDESK_SERVER`), supaya pelanggan tidak perlu
/// mengatur apa pun.
pub fn built_in() -> Option<ServerCode> { option_env!("FALDESK_SERVER").and_then(|t| t.parse().ok()) }

/// Yang disimpan pengguna, atau yang ditanam.
pub fn server_code() -> Result<Option<ServerCode>> {
    match std::fs::read_to_string(data_dir()?.join("server.txt")) { Ok(t) => t.parse().map(Some), Err(_) => Ok(built_in()) }
}

/// Kode bawaan tidak ikut disimpan, supaya versi berikutnya bisa menggantinya.
pub fn save_server_code(code: Option<&ServerCode>) -> Result<()> {
    let file = data_dir()?.join("server.txt");
    match code.filter(|c| built_in().as_ref() != Some(c)) {
        Some(c) => std::fs::write(file, c.to_string())?,
        None => if file.exists() { std::fs::remove_file(file)? },
    }
    Ok(())
}

#[cfg(windows)]
pub fn pc_name() -> String { std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into()) }

/// Nama yang tampil di Pengaturan Sistem, bukan nama jaringannya.
#[cfg(not(windows))]
pub fn pc_name() -> String {
    let out = std::process::Command::new("/usr/sbin/scutil").args(["--get", "ComputerName"]).output();
    out.ok().and_then(|o| String::from_utf8(o.stdout).ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Mac".into())
}

/// ID terakhir dari server, supaya tetap bisa dipakai di LAN saat offline.
pub struct IdFile { server: Option<String>, pub id: Option<u32> }

impl IdFile {
    pub fn open(server: Option<&ServerCode>) -> Result<Self> {
        let server = server.map(|s| s.id.to_string());
        let saved = std::fs::read_to_string(data_dir()?.join("id.txt")).unwrap_or_default();
        let id = saved.split_once(' ').filter(|(s, _)| Some(*s) == server.as_deref()).and_then(|(_, i)| i.trim().parse().ok());
        Ok(Self { server, id })
    }

    pub fn save(&mut self, id: u32) -> Result<()> {
        self.id = Some(id);
        Ok(std::fs::write(data_dir()?.join("id.txt"), format!("{} {id}", self.server.as_deref().unwrap_or_default()))?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Look { #[default] System, Light, Dark }

/// Yang pernah disambungkan. PIN sengaja tidak pernah disimpan: login yang
/// tersimpan ada di PC tujuan, dan `key` memastikan yang dituju memang PC itu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent { pub label: String, pub target: String, #[serde(default)] pub key: Option<EndpointId> }

/// Sebanyak ini yang diingat, selain yang loginnya tersimpan.
const RECENT: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs { pub name: String, pub look: Look, pub view_only: bool, /** Dipakai tanpa dipasang. */ pub portable: bool, /** Hanya menerima PIN; orang di PC ini tidak pernah ditanya. */ pub pin_only: bool, /** Sudah diberi tahu bahwa FalDesk tetap berjalan setelah ditutup. */ pub told_tray: bool, /** Tidak tidur sendiri selagi tercolok listrik. */ pub ready: bool, /** Berbagi clipboard selama sesi. */ pub clip: bool, /** Yang mengendalikan boleh menghitamkan monitor PC ini. */ pub dark: bool, pub recent: Vec<Recent> }

impl Default for Prefs { fn default() -> Self { Self { name: pc_name(), look: Look::System, view_only: false, portable: false, pin_only: false, told_tray: false, ready: false, clip: true, dark: false, recent: vec![] } } }

impl Prefs {
    /// Berkas yang hilang atau rusak kembali ke bawaan; isinya hanya selera.
    pub fn load() -> Self {
        data_dir().ok().and_then(|d| std::fs::read(d.join("settings.json")).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> { Ok(std::fs::write(data_dir()?.join("settings.json"), serde_json::to_vec_pretty(self)?)?) }

    pub fn remember(&mut self, r: Recent) {
        self.recent.retain(|o| o.target != r.target && (o.key.is_none() || o.key != r.key));
        self.recent.insert(0, r);
        let mut plain = 0;
        self.recent.retain(|o| { plain += o.key.is_none() as usize; o.key.is_some() || plain <= RECENT });
    }

    pub fn has_login(&self, key: EndpointId) -> bool { self.recent.iter().any(|r| r.key == Some(key)) }

    /// Apakah yang diketik, ID atau nama, menuju PC yang loginnya tersimpan.
    pub fn has_login_at(&self, typed: &str) -> bool {
        let same = |a: &str| match (id::parse(a), id::parse(typed)) { (Some(a), Some(b)) => a == b, (None, None) => a.eq_ignore_ascii_case(typed.trim()), _ => false };
        self.recent.iter().any(|r| r.key.is_some() && (same(&r.target) || same(&r.label)))
    }

    /// Barisnya tetap ada; hanya loginnya yang dilupakan.
    pub fn forget_login(&mut self, key: EndpointId) { for r in &mut self.recent { if r.key == Some(key) { r.key = None; } } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_list_is_short_unique_and_newest_first() {
        let mut p = Prefs { recent: vec![], ..Default::default() };
        for t in ["a", "b", "a", "c", "d", "e"] { p.remember(Recent { label: t.to_uppercase(), target: t.into(), key: None }); }
        assert_eq!(p.recent.iter().map(|r| r.target.as_str()).collect::<Vec<_>>(), ["e", "d", "c", "a"]);
        assert_eq!(serde_json::from_str::<Prefs>("{\"look\":\"Dark\"}").unwrap().look, Look::Dark);
        let old = serde_json::from_str::<Prefs>(r#"{"recent":[{"label":"A","target":"a"}]}"#).unwrap();
        assert_eq!(old.recent, [Recent { label: "A".into(), target: "a".into(), key: None }], "catatan dari versi lama hilang");
    }

    #[test]
    fn a_saved_login_is_never_pushed_out_and_follows_its_pc() {
        let key = SecretKey::generate().public();
        let mut p = Prefs { recent: vec![], ..Default::default() };
        p.remember(Recent { label: "KANTOR".into(), target: "KANTOR".into(), key: Some(key) });
        for t in ["a", "b", "c", "d", "e"] { p.remember(Recent { label: t.into(), target: t.into(), key: None }); }
        assert!(p.has_login(key) && p.recent.len() == 5);
        // PC yang sama, kini dicapai lewat ID.
        p.remember(Recent { label: "KANTOR".into(), target: "123 456 789".into(), key: Some(key) });
        assert_eq!(p.recent.iter().filter(|r| r.label == "KANTOR").count(), 1);
        let p2: Prefs = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert!(p2.has_login(key));
        assert!(p2.has_login_at("123456789") && p2.has_login_at(" kantor") && !p2.has_login_at("a") && !p2.has_login_at("123 456 780"));
        p.forget_login(key);
        assert!(!p.has_login(key) && p.recent[0].label == "KANTOR");
    }
}
