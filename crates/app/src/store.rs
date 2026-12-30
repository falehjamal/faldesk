//! Yang diingat antar pemakaian, di `%LOCALAPPDATA%\FalDesk`, atau
//! `~/Library/Application Support/FalDesk` di macOS.
use anyhow::{Context, Result};
use rf_net::{SecretKey, ServerCode};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::OnceLock;

/// Diisi aplikasi Android, yang baru tahu foldernya saat berjalan.
pub static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn data_dir() -> Result<PathBuf> {
    let dir = match DATA_DIR.get().map(|d| d.clone().into_os_string()).or_else(|| std::env::var_os("FALDESK_DATA")) {
        Some(d) => PathBuf::from(d),
        None if cfg!(target_os = "macos") => PathBuf::from(std::env::var_os("HOME").context("HOME tidak ada")?).join("Library/Application Support/FalDesk"),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA tidak ada")?).join("FalDesk"),
    };
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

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

/// Yang pernah disambungkan. PIN sengaja tidak pernah disimpan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent { pub label: String, pub target: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs { pub name: String, pub look: Look, pub view_only: bool, /** Dipakai tanpa dipasang. */ pub portable: bool, pub recent: Vec<Recent> }

impl Default for Prefs { fn default() -> Self { Self { name: pc_name(), look: Look::System, view_only: false, portable: false, recent: vec![] } } }

impl Prefs {
    /// Berkas yang hilang atau rusak kembali ke bawaan; isinya hanya selera.
    pub fn load() -> Self {
        data_dir().ok().and_then(|d| std::fs::read(d.join("settings.json")).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> { Ok(std::fs::write(data_dir()?.join("settings.json"), serde_json::to_vec_pretty(self)?)?) }

    pub fn remember(&mut self, r: Recent) {
        self.recent.retain(|o| o.target != r.target);
        self.recent.insert(0, r);
        self.recent.truncate(4);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_list_is_short_unique_and_newest_first() {
        let mut p = Prefs { recent: vec![], ..Default::default() };
        for t in ["a", "b", "a", "c", "d", "e"] { p.remember(Recent { label: t.to_uppercase(), target: t.into() }); }
        assert_eq!(p.recent.iter().map(|r| r.target.as_str()).collect::<Vec<_>>(), ["e", "d", "c", "a"]);
        assert_eq!(serde_json::from_str::<Prefs>("{\"look\":\"Dark\"}").unwrap().look, Look::Dark);
    }
}
